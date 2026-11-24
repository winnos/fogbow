use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    rc::Rc,
};

use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

use crate::{
    Resolution, ResolveError, Via,
    probe::{append_extension, probe},
};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_CONFIG_FILES: usize = 16;

#[derive(Clone, Default)]
pub(crate) struct Options {
    paths: Option<Rc<Paths>>,
    base_url: Option<BaseUrl>,
}

struct Paths {
    config: PathBuf,
    entries: Vec<(String, Vec<String>)>,
}

#[derive(Clone)]
struct BaseUrl {
    config: PathBuf,
    directory: PathBuf,
}

impl Options {
    fn overlay(&mut self, other: Self) {
        if other.paths.is_some() {
            self.paths = other.paths;
        }
        if other.base_url.is_some() {
            self.base_url = other.base_url;
        }
    }

    fn has_resolution_rules(&self) -> bool {
        self.paths.is_some() || self.base_url.is_some()
    }

    pub(crate) fn resolve_paths(&self, specifier: &str) -> Option<Resolution> {
        let paths = self.paths.as_ref()?;
        let mut wildcard = None;
        let mut exact = None;
        for (pattern, targets) in &paths.entries {
            if let Some((prefix, suffix)) = pattern.split_once('*') {
                if !suffix.contains('*')
                    && let Some(capture) = specifier
                        .strip_prefix(prefix)
                        .and_then(|rest| rest.strip_suffix(suffix))
                    && wildcard
                        .as_ref()
                        .is_none_or(|(len, _, _)| prefix.len() > *len)
                {
                    wildcard = Some((prefix.len(), targets, capture));
                }
            } else if pattern == specifier {
                exact = Some(targets);
                break;
            }
        }
        let (targets, capture) = match exact {
            Some(targets) => (targets, None),
            None => {
                let (_, targets, capture) = wildcard?;
                (targets, Some(capture))
            }
        };
        let directory = self.base_url.as_ref().map_or_else(
            || paths.config.parent(),
            |base| Some(base.directory.as_path()),
        )?;
        let path = targets.iter().find_map(|target| {
            let candidate = match capture {
                Some(capture) => directory.join(target.replacen('*', capture, 1)),
                None => directory.join(target),
            };
            probe(&candidate)
        })?;
        Some(Resolution {
            path,
            via: Via::TsconfigPaths {
                config: paths.config.clone(),
            },
        })
    }

    pub(crate) fn resolve_base_url(&self, specifier: &str) -> Option<Resolution> {
        let base = self.base_url.as_ref()?;
        Some(Resolution {
            path: probe(&base.directory.join(specifier))?,
            via: Via::BaseUrl {
                config: base.config.clone(),
            },
        })
    }
}

pub(crate) fn discover(root: &Path, directory: &Path) -> Result<Options, ResolveError> {
    for directory in directory
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
    {
        for name in ["tsconfig.json", "jsconfig.json"] {
            if let Some(config) = config_file(root, &directory.join(name))? {
                return Loader {
                    root,
                    loaded: HashMap::new(),
                }
                .load(config, name == "tsconfig.json");
            }
        }
    }
    Ok(Options::default())
}

struct Loader<'a> {
    root: &'a Path,
    // An unfinished entry marks a cycle on the current extends chain.
    loaded: HashMap<PathBuf, Option<Options>>,
}

impl Loader<'_> {
    fn load(&mut self, config: PathBuf, follow_references: bool) -> Result<Options, ResolveError> {
        if let Some(cached) = self.loaded.get(&config) {
            return Ok(cached.clone().unwrap_or_default());
        }
        if self.loaded.len() == MAX_CONFIG_FILES {
            return Ok(Options::default());
        }
        self.loaded.insert(config.clone(), None);
        let options = self.read_options(&config, follow_references)?;
        self.loaded.insert(config, Some(options.clone()));
        Ok(options)
    }

    fn read_options(
        &mut self,
        config: &Path,
        follow_references: bool,
    ) -> Result<Options, ResolveError> {
        let source = read_config(config)?;
        let file = config.to_string_lossy();
        let value = jsonc::parse(&file, &source).map_err(ResolveError::Config)?;
        let object = value.as_object().ok_or_else(|| {
            ResolveError::Config(ConfigError::at(
                &file,
                &source,
                value.range().start,
                "Expected a configuration object",
            ))
        })?;
        let directory = config.parent().unwrap_or(self.root);
        let mut options = Options::default();
        if let Some(property) = object.get("extends") {
            let entries = property.value.as_array().map_or_else(
                || std::slice::from_ref(&property.value),
                |array| array.elements.as_slice(),
            );
            for entry in entries.iter().filter_map(string) {
                if self.loaded.len() == MAX_CONFIG_FILES {
                    break;
                }
                if let Some(parent) = self.extends(directory, entry)? {
                    options.overlay(self.load(parent, false)?);
                }
            }
        }
        if let Some(compiler) = object.get_object("compilerOptions") {
            let paths = compiler.get_object("paths").map(|paths| {
                Rc::new(Paths {
                    config: config.to_owned(),
                    entries: paths
                        .properties
                        .iter()
                        .filter_map(|property| {
                            let targets = property.value.as_array()?.elements.iter();
                            Some((
                                property.name.as_str().to_owned(),
                                targets.filter_map(string).map(str::to_owned).collect(),
                            ))
                        })
                        .collect(),
                })
            });
            let base_url = compiler.get_string("baseUrl").map(|base| BaseUrl {
                config: config.to_owned(),
                directory: directory.join(base.value.as_ref()),
            });
            options.overlay(Options { paths, base_url });
        }
        if follow_references
            && !options.has_resolution_rules()
            && let Some(references) = object.get_array("references")
        {
            for reference in &references.elements {
                if self.loaded.len() == MAX_CONFIG_FILES {
                    break;
                }
                if let Some(path) = reference
                    .as_object()
                    .and_then(|entry| entry.get_string("path"))
                {
                    let path = directory.join(path.value.as_ref());
                    let referenced = match config_file(self.root, &path)? {
                        Some(file) => Some(file),
                        None => config_file(self.root, &path.join("tsconfig.json"))?,
                    };
                    if let Some(referenced) = referenced {
                        let candidate = self.load(referenced, false)?;
                        if candidate.has_resolution_rules() {
                            return Ok(candidate);
                        }
                    }
                }
            }
        }
        Ok(options)
    }

    fn extends(&self, directory: &Path, specifier: &str) -> Result<Option<PathBuf>, ResolveError> {
        if specifier.starts_with("./") || specifier.starts_with("../") {
            let path = directory.join(specifier);
            return if path.extension().is_some_and(|ext| ext == "json") {
                config_file(self.root, &path)
            } else {
                self.file_or_json(&path)
            };
        }
        // Scoped package names use two components before the optional subpath.
        let components = specifier.split('/');
        if !components.clone().all(|part| {
            !part.is_empty() && !matches!(part, "." | "..") && !part.contains(['\\', ':'])
        }) {
            return Ok(None);
        }
        let bare_components = if specifier.starts_with('@') { 2 } else { 1 };
        let component_count = components.count();
        if component_count < bare_components {
            return Ok(None);
        }
        for directory in directory
            .ancestors()
            .take_while(|dir| dir.starts_with(self.root))
        {
            let package = directory.join("node_modules").join(specifier);
            let config = if component_count == bare_components {
                self.package_config(&package)?
            } else {
                self.file_or_json(&package)?
            };
            if config.is_some() {
                return Ok(config);
            }
        }
        Ok(None)
    }

    fn file_or_json(&self, path: &Path) -> Result<Option<PathBuf>, ResolveError> {
        let file = config_file(self.root, path)?;
        if file.is_none() {
            return config_file(self.root, &append_extension(path, "json"));
        }
        Ok(file)
    }

    fn package_config(&self, package: &Path) -> Result<Option<PathBuf>, ResolveError> {
        if let Some(manifest) = config_file(self.root, &package.join("package.json"))? {
            let source = read_config(&manifest)?;
            let value =
                jsonc::parse(&manifest.to_string_lossy(), &source).map_err(ResolveError::Config)?;
            if let Some(config) = value
                .as_object()
                .and_then(|object| object.get_string("tsconfig"))
            {
                return config_file(self.root, &package.join(config.value.as_ref()));
            }
        }
        config_file(self.root, &package.join("tsconfig.json"))
    }
}

fn string<'a>(value: &'a Value<'_>) -> Option<&'a str> {
    value.as_string_lit().map(|literal| literal.value.as_ref())
}

fn config_file(root: &Path, path: &Path) -> Result<Option<PathBuf>, ResolveError> {
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(ResolveError::Io(error)),
    };
    if !canonical.starts_with(root) {
        return Ok(None);
    }
    let metadata = canonical.metadata().map_err(ResolveError::Io)?;
    Ok(metadata.is_file().then_some(canonical))
}

fn read_config(path: &Path) -> Result<String, ResolveError> {
    let mut source = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut source))
        .map_err(ResolveError::Io)?;
    if source.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ResolveError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Configuration exceeds 1 MiB: {}", path.display()),
        )));
    }
    Ok(source)
}
