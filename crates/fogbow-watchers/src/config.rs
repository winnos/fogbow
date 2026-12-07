use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{self, Read},
    path::Path,
};

use fogbow_project::{
    TrustStore,
    jsonc::{self, ConfigError, Ranged, Value},
    watch::WatchError,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::filter::Filter;

pub(crate) const CONFIG_PATH: &str = ".fogbow/watchers.json";
pub(crate) const MAX_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub files: Vec<String>,
    pub exclude: Vec<String>,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub debounce_ms: u64,
    pub output_filter: Option<String>,
    pub output_paths: Vec<String>,
    pub auto_save: bool,
}

#[derive(Debug)]
pub enum WatchersError {
    Untrusted,
    Config(ConfigError),
    Io(io::Error),
    Watch(WatchError),
}

impl fmt::Display for WatchersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::Config(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Watch(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for WatchersError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Untrusted => None,
            Self::Config(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Watch(error) => Some(error),
        }
    }
}

/// Reads `.fogbow/watchers.json`. A missing file is an empty list.
pub fn load_rules(project_root: &Path, trust: &TrustStore) -> Result<Vec<Rule>, WatchersError> {
    Ok(read(project_root, trust.directory())?
        .into_iter()
        .map(|compiled| compiled.rule)
        .collect())
}

pub(crate) struct CompiledRule {
    pub(crate) rule: Rule,
    pub(crate) files: GlobSet,
    pub(crate) exclude: GlobSet,
    pub(crate) filter: Option<Filter>,
}

pub(crate) fn read(root: &Path, trust_dir: &Path) -> Result<Vec<CompiledRule>, WatchersError> {
    if !TrustStore::load(trust_dir).is_trusted(root) {
        return Err(WatchersError::Untrusted);
    }
    let path = fogbow_project::legacy::config_file(root, CONFIG_PATH);
    let Some(source) = read_source(&path)? else {
        return Ok(Vec::new());
    };
    parse_rules(&path.to_string_lossy(), &source).map_err(WatchersError::Config)
}

pub(crate) fn read_source(path: &Path) -> Result<Option<String>, WatchersError> {
    let io_error = WatchersError::Io;
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(io_error(io::Error::other(
                "Watcher configuration must be a regular file",
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(io_error)?
        .take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    check_source_size(bytes.len())?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| io_error(io::Error::new(io::ErrorKind::InvalidData, error)))
}

pub(crate) fn check_source_size(size: usize) -> Result<(), WatchersError> {
    if size > MAX_CONFIG_BYTES {
        return Err(WatchersError::Io(io::Error::other(
            "Watcher configuration is too large (maximum 1 MiB)",
        )));
    }
    Ok(())
}

pub(crate) fn parse_rules(file: &str, source: &str) -> Result<Vec<CompiledRule>, ConfigError> {
    Config { file, source }.parse()
}

struct Config<'a> {
    file: &'a str,
    source: &'a str,
}

impl Config<'_> {
    fn parse(&self) -> Result<Vec<CompiledRule>, ConfigError> {
        let value = jsonc::parse(self.file, self.source)?;
        let object = value
            .as_object()
            .ok_or_else(|| self.error(&value, "Expected a watchers configuration object"))?;
        let mut watchers = None;
        for property in &object.properties {
            if property.name.as_str() != "watchers" {
                return Err(self.error(&property.name, "Unknown watchers configuration key"));
            }
            watchers = Some(&property.value);
        }
        let watchers = watchers.ok_or_else(|| self.error(&value, "Missing key 'watchers'"))?;
        let rules = self.array(watchers)?;
        let mut names = BTreeSet::new();
        rules
            .iter()
            .map(|rule| self.rule(rule, &mut names))
            .collect()
    }

    fn rule(
        &self,
        value: &Value<'_>,
        names: &mut BTreeSet<String>,
    ) -> Result<CompiledRule, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a watcher rule object"))?;
        let mut name = None;
        let mut program = None;
        let mut files = None;
        let mut exclude = (Vec::new(), GlobSet::empty());
        let mut enabled = true;
        let mut args = Vec::new();
        let mut cwd = "$ProjectRoot$".to_owned();
        let mut debounce_ms = 300;
        let mut filter = None;
        let mut output_filter = None;
        let mut output_paths = Vec::new();
        let mut auto_save = false;
        for property in &object.properties {
            let field = &property.value;
            match property.name.as_str() {
                "name" => name = Some((self.string(field)?, field)),
                "program" => program = Some(self.string(field)?),
                "files" => files = Some(self.globs(field)?),
                "exclude" => exclude = self.globs(field)?,
                "enabled" => {
                    enabled = field
                        .as_boolean_lit()
                        .ok_or_else(|| self.error(field, "Expected a boolean"))?
                        .value;
                }
                "args" => {
                    args = self
                        .array(field)?
                        .iter()
                        .map(|arg| self.string(arg))
                        .collect::<Result<_, _>>()?;
                }
                "cwd" => cwd = self.string(field)?,
                "debounce_ms" => {
                    debounce_ms = field
                        .as_number_lit()
                        .and_then(|number| number.value.parse().ok())
                        .ok_or_else(|| self.error(field, "Expected an unsigned integer"))?;
                }
                "output_filter" => {
                    let template = self.string(field)?;
                    filter =
                        Some(Filter::new(&template).map_err(|error| self.error(field, error))?);
                    output_filter = Some(template);
                }
                "output_paths" => {
                    output_paths = self
                        .array(field)?
                        .iter()
                        .map(|path| self.string(path))
                        .collect::<Result<_, _>>()?;
                }
                "auto_save" => {
                    auto_save = field
                        .as_boolean_lit()
                        .ok_or_else(|| self.error(field, "Expected a boolean"))?
                        .value;
                }
                key => return Err(self.error(&property.name, format!("Unknown rule key '{key}'"))),
            }
        }
        let (name, name_value) = name.ok_or_else(|| self.error(value, "Missing key 'name'"))?;
        let (file_patterns, files) =
            files.ok_or_else(|| self.error(value, "Missing key 'files'"))?;
        let program = program.ok_or_else(|| self.error(value, "Missing key 'program'"))?;
        if !names.insert(name.clone()) {
            return Err(self.error(name_value, format!("Duplicate rule name '{name}'")));
        }
        Ok(CompiledRule {
            rule: Rule {
                name,
                enabled,
                files: file_patterns,
                exclude: exclude.0,
                program,
                args,
                cwd,
                debounce_ms,
                output_filter,
                output_paths,
                auto_save,
            },
            files,
            exclude: exclude.1,
            filter,
        })
    }

    fn globs(&self, value: &Value<'_>) -> Result<(Vec<String>, GlobSet), ConfigError> {
        let mut patterns = Vec::new();
        let mut builder = GlobSetBuilder::new();
        for element in self.array(value)? {
            let pattern = self.string(element)?;
            let glob = GlobBuilder::new(&pattern)
                .literal_separator(true)
                .build()
                .map_err(|error| self.error(element, error.to_string()))?;
            builder.add(glob);
            patterns.push(pattern);
        }
        let set = builder
            .build()
            .map_err(|error| self.error(value, error.to_string()))?;
        Ok((patterns, set))
    }

    fn array<'a, 'b>(&self, value: &'a Value<'b>) -> Result<&'a [Value<'b>], ConfigError> {
        value
            .as_array()
            .map(|array| array.elements.as_slice())
            .ok_or_else(|| self.error(value, "Expected an array"))
    }

    fn string(&self, value: &Value<'_>) -> Result<String, ConfigError> {
        value
            .as_string_lit()
            .map(|string| string.value.to_string())
            .ok_or_else(|| self.error(value, "Expected a string"))
    }

    fn error(&self, at: &impl Ranged, message: impl Into<String>) -> ConfigError {
        ConfigError::at(self.file, self.source, at.range().start, message)
    }
}
