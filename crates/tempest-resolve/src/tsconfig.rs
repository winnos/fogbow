use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

use crate::{
    Resolution, ResolveError, Via,
    probe::{append_extension, probe},
    resolve::{config_file, read_config},
};

const MAX_CONFIG_FILES: usize = 16;

#[derive(Clone, Default)]
pub(crate) struct Options {
    paths: Option<Arc<Paths>>,
    base_url: Option<BaseUrl>,
    compiler: CompilerOptions,
    coverage: Coverage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompilerOptions {
    pub no_implicit_override: Option<bool>,
    pub jsx: Option<String>,
    pub jsx_factory: Option<String>,
    pub jsx_fragment_factory: Option<String>,
}

#[derive(Clone, Default)]
struct Coverage {
    files: Option<Arc<Patterns>>,
    include: Option<Arc<Patterns>>,
    exclude: Option<Arc<Patterns>>,
}

struct Patterns {
    directory: PathBuf,
    entries: Vec<String>,
}

impl Coverage {
    fn includes(&self, file: &Path, config: &Path) -> bool {
        if self.files.as_ref().is_some_and(|files| {
            files.entries.iter().any(|entry| {
                files
                    .directory
                    .join(entry.replace('\\', "/"))
                    .canonicalize()
                    .as_deref()
                    .ok()
                    == Some(file)
            })
        }) {
            return true;
        }
        let excluded = self.exclude.as_ref().map_or_else(
            || {
                file.components().any(|part| {
                    matches!(
                        part.as_os_str().to_str(),
                        Some("node_modules" | "bower_components" | "jspm_packages")
                    )
                })
            },
            |patterns| patterns.matches(file, true),
        );
        !excluded
            && self.include.as_ref().map_or_else(
                || {
                    self.files.is_none()
                        && config
                            .parent()
                            .is_some_and(|directory| file.starts_with(directory))
                },
                |patterns| patterns.matches(file, false),
            )
    }
}

impl Patterns {
    fn matches(&self, file: &Path, exclude: bool) -> bool {
        self.entries.iter().any(|entry| {
            let entry = entry.replace('\\', "/");
            let mut path = PathBuf::new();
            for component in self.directory.join(&entry).components() {
                if component == std::path::Component::ParentDir {
                    path.pop();
                } else {
                    path.push(component);
                }
            }
            let Some(path) = path.to_str() else {
                return false;
            };
            let mut pattern = String::new();
            for character in path.chars() {
                if matches!(character, '[' | ']' | '{' | '}') {
                    pattern.push('\\');
                }
                pattern.push(character);
            }
            let directory = entry
                .rsplit('/')
                .find(|part| !part.is_empty())
                .is_some_and(|part| !part.contains(['.', '*', '?']));
            glob_matches(&pattern, file)
                || ((directory || exclude)
                    && glob_matches(&format!("{}/**", pattern.trim_end_matches('/')), file))
        })
    }
}

fn glob_matches(pattern: &str, file: &Path) -> bool {
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .is_ok_and(|glob| glob.compile_matcher().is_match(file))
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
        self.compiler.no_implicit_override = other
            .compiler
            .no_implicit_override
            .or(self.compiler.no_implicit_override);
        self.compiler.jsx = other.compiler.jsx.or(self.compiler.jsx.take());
        self.compiler.jsx_factory = other
            .compiler
            .jsx_factory
            .or(self.compiler.jsx_factory.take());
        self.compiler.jsx_fragment_factory = other
            .compiler
            .jsx_fragment_factory
            .or(self.compiler.jsx_fragment_factory.take());
        self.coverage.files = other.coverage.files.or(self.coverage.files.take());
        self.coverage.include = other.coverage.include.or(self.coverage.include.take());
        self.coverage.exclude = other.coverage.exclude.or(self.coverage.exclude.take());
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
    let Some((config, follow_references)) = nearest_config(root, directory)? else {
        return Ok(Options::default());
    };
    Loader {
        root,
        loaded: HashMap::new(),
        compiler_file: None,
        manifests: RefCell::default(),
    }
    .load(config, follow_references)
}

fn nearest_config(root: &Path, directory: &Path) -> Result<Option<(PathBuf, bool)>, ResolveError> {
    for directory in directory
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
    {
        for name in ["tsconfig.json", "jsconfig.json"] {
            if let Some(config) = config_file(root, &directory.join(name))? {
                return Ok(Some((config, name == "tsconfig.json")));
            }
        }
    }
    Ok(None)
}

/// Literal search terms from effective TypeScript path rules that can resolve to a target.
/// The boolean indicates a catch-all alias with no literal text to search for.
pub fn path_alias_search_terms(
    root: &Path,
    target: &Path,
    script_extensions: &[&str],
) -> io::Result<(BTreeSet<String>, bool)> {
    let files = tempest_project::index_files(root)?;
    let directories: HashSet<_> = files
        .iter()
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| script_extensions.contains(&ext))
        })
        .filter_map(|path| path.parent())
        .collect();
    let configs: HashSet<_> = directories
        .into_iter()
        .filter_map(|directory| nearest_config(root, &root.join(directory)).ok().flatten())
        .collect();
    let mut spellings = vec![target.to_owned(), target.with_extension("")];
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    for (extension, runtime) in [
        (".d.ts", "js"),
        (".d.mts", "mjs"),
        (".d.cts", "cjs"),
        (".ts", "js"),
        (".tsx", "jsx"),
        (".mts", "mjs"),
        (".cts", "cjs"),
    ] {
        if let Some(stem) = file_name.strip_suffix(extension) {
            spellings.push(target.with_file_name(stem));
            spellings.push(target.with_file_name(format!("{stem}.{runtime}")));
            break;
        }
    }
    if file_name.starts_with("index.")
        && let Some(parent) = target.parent()
    {
        spellings.push(parent.to_owned());
    }

    let mut terms = BTreeSet::new();
    let mut catch_all = false;
    for (config, references) in configs {
        let mut loader = Loader {
            root,
            loaded: HashMap::new(),
            compiler_file: None,
            manifests: RefCell::default(),
        };
        let Ok(options) = loader.load(config, references) else {
            continue;
        };
        let Some(paths) = &options.paths else {
            continue;
        };
        let Some(directory) = options
            .base_url
            .as_ref()
            .map(|base| base.directory.as_path())
            .or_else(|| paths.config.parent())
        else {
            continue;
        };
        let resolves_to_target = |specifier: &str| {
            options
                .resolve_paths(specifier)
                .is_some_and(|result| result.path == target)
        };
        for (key, mappings) in &paths.entries {
            let Some((prefix, suffix)) = key.split_once('*') else {
                if resolves_to_target(key) {
                    terms.insert(key.clone());
                }
                continue;
            };
            if suffix.contains('*') {
                continue;
            }
            for mapping in mappings {
                if let Some((before, after)) = mapping.split_once('*') {
                    let (parent, leaf) = before.rsplit_once('/').unwrap_or(("", before));
                    let Ok(parent) = directory.join(parent).canonicalize() else {
                        continue;
                    };
                    for spelling in &spellings {
                        let capture = spelling
                            .strip_prefix(&parent)
                            .ok()
                            .and_then(Path::to_str)
                            .and_then(|path| path.strip_prefix(leaf)?.strip_suffix(after));
                        if let Some(capture) = capture {
                            let specifier = format!("{prefix}{capture}{suffix}");
                            if !specifier.is_empty() && resolves_to_target(&specifier) {
                                terms.insert(specifier);
                            }
                        }
                    }
                } else if probe(&directory.join(mapping)).as_deref() == Some(target) {
                    if let Some(literal) =
                        [prefix, suffix].into_iter().find(|text| !text.is_empty())
                    {
                        terms.insert(literal.to_owned());
                    } else {
                        catch_all = true;
                    }
                }
            }
        }
    }
    Ok((terms, catch_all))
}

struct Loader<'a> {
    root: &'a Path,
    // An unfinished entry marks a cycle on the current extends chain.
    loaded: HashMap<PathBuf, Option<Options>>,
    compiler_file: Option<&'a Path>,
    manifests: RefCell<BTreeSet<PathBuf>>,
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
                Arc::new(Paths {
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
            let boolean = |name| {
                compiler.get(name).and_then(|entry| match &entry.value {
                    Value::BooleanLit(value) => Some(value.value),
                    _ => None,
                })
            };
            let text = |name| {
                compiler
                    .get_string(name)
                    .map(|entry| entry.value.to_string())
            };
            options.overlay(Options {
                paths,
                base_url,
                compiler: CompilerOptions {
                    no_implicit_override: boolean("noImplicitOverride"),
                    jsx: text("jsx"),
                    jsx_factory: text("jsxFactory"),
                    jsx_fragment_factory: text("jsxFragmentFactory"),
                },
                coverage: Coverage::default(),
            });
        }
        if self.compiler_file.is_some() {
            let patterns = |name| {
                object.get_array(name).map(|array| {
                    Arc::new(Patterns {
                        directory: directory.to_owned(),
                        entries: array
                            .elements
                            .iter()
                            .filter_map(string)
                            .map(str::to_owned)
                            .collect(),
                    })
                })
            };
            options.coverage.files = patterns("files").or(options.coverage.files);
            options.coverage.include = patterns("include").or(options.coverage.include);
            options.coverage.exclude = patterns("exclude").or(options.coverage.exclude);
        }
        if follow_references
            && (self.compiler_file.is_some() || !options.has_resolution_rules())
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
                    if let Some(referenced) = referenced.filter(|referenced| referenced != config) {
                        let candidate = match self.load(referenced.clone(), false) {
                            Ok(candidate) => candidate,
                            Err(_) if self.compiler_file.is_some() => continue,
                            Err(error) => return Err(error),
                        };
                        if let Some(file) = self.compiler_file {
                            if candidate.coverage.includes(file, &referenced) {
                                options.compiler = candidate.compiler;
                                break;
                            }
                        } else if candidate.has_resolution_rules() {
                            options.paths = candidate.paths;
                            options.base_url = candidate.base_url;
                            break;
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
            self.manifests.borrow_mut().insert(manifest.clone());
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

/// Read flags from the nearest trusted configuration or the solution reference for this file.
pub fn compiler_options(root: &Path, file: &Path, trusted: bool) -> CompilerOptions {
    if !trusted {
        return CompilerOptions::default();
    }
    let (Ok(root), Ok(file)) = (root.canonicalize(), file.canonicalize()) else {
        return CompilerOptions::default();
    };
    file.parent()
        .and_then(|directory| nearest_config(&root, directory).ok().flatten())
        .and_then(|(config, follow_references)| {
            Loader {
                root: &root,
                loaded: HashMap::new(),
                compiler_file: Some(&file),
                manifests: RefCell::default(),
            }
            .load(config, follow_references)
            .ok()
        })
        .map(|options| options.compiler)
        .unwrap_or_default()
}

fn string<'a>(value: &'a Value<'_>) -> Option<&'a str> {
    value.as_string_lit().map(|literal| literal.value.as_ref())
}

pub(crate) fn table_options(
    root: &Path,
    directory: &Path,
) -> Result<(Options, BTreeSet<PathBuf>), ResolveError> {
    let Some((config, follow_references)) = nearest_config(root, directory)? else {
        return Ok((Options::default(), BTreeSet::new()));
    };
    let mut loader = Loader {
        root,
        compiler_file: None,
        loaded: HashMap::new(),
        manifests: RefCell::default(),
    };
    let options = loader.load(config, follow_references)?;
    let mut inputs = loader.manifests.into_inner();
    inputs.extend(loader.loaded.into_keys());
    Ok((options, inputs))
}

impl Options {
    pub(crate) fn aliases(&self) -> impl Iterator<Item = crate::AliasRule> + '_ {
        self.paths.iter().flat_map(|paths| {
            let directory = self.base_url.as_ref().map_or_else(
                || paths.config.parent().unwrap(),
                |base| base.directory.as_path(),
            );
            paths.entries.iter().flat_map(move |(key, targets)| {
                targets.iter().map(move |target| crate::AliasRule {
                    key: key.clone(),
                    target: directory.join(target),
                    exact: !key.contains('*'),
                    via: Via::TsconfigPaths {
                        config: paths.config.clone(),
                    },
                })
            })
        })
    }
}
