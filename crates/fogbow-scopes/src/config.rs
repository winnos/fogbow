use std::{
    collections::HashSet,
    fmt, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use fogbow_project::{
    jsonc::{self, ConfigError, Ranged, Value},
    legacy::config_file,
    read_bounded, resolve_path,
};

use crate::{BuiltIn, Matcher, PatternError};

pub const CONFIG_PATH: &str = ".fogbow/scopes.json";
pub(crate) const MAX_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub name: String,
    pub pattern: String,
}

#[derive(Clone, Debug)]
pub struct LoadedScope {
    pub scope: Scope,
    pub matcher: Result<Arc<Matcher>, PatternError>,
}

#[derive(Debug)]
pub enum ScopesError {
    Config(ConfigError),
    Io(io::Error),
}

impl fmt::Display for ScopesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => error.fmt(formatter),
            Self::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ScopesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

#[derive(Debug)]
pub struct ScopeFile {
    pub(crate) path: PathBuf,
    pub(crate) source: Option<String>,
    pub(crate) scopes: Vec<LoadedScope>,
}

impl ScopeFile {
    /// Read the project's scopes. A missing file is an empty list.
    pub fn load(root: &Path) -> Result<Self, ScopesError> {
        let root = root.canonicalize().map_err(ScopesError::Io)?;
        let path = config_file(&root, CONFIG_PATH);
        let source = read_source(&configuration_path(&root, &path)?)?;
        let scopes = match &source {
            Some(source) => {
                parse_scopes(&config_label(&root, &path), source).map_err(ScopesError::Config)?
            }
            None => Vec::new(),
        };
        Ok(Self {
            path,
            source,
            scopes,
        })
    }

    pub fn scopes(&self) -> &[LoadedScope] {
        &self.scopes
    }
}

pub(crate) fn config_label<'a>(root: &Path, path: &'a Path) -> std::borrow::Cow<'a, str> {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy()
}

pub(crate) fn configuration_path(root: &Path, path: &Path) -> Result<PathBuf, ScopesError> {
    let parent = path.parent().expect("scopes configuration directory");
    let directory = resolve_path(parent).map_err(ScopesError::Io)?;
    let file = directory.join(path.file_name().expect("scopes configuration file"));
    if !directory.starts_with(root)
        || !resolve_path(&file)
            .map_err(ScopesError::Io)?
            .starts_with(root)
    {
        return Err(ScopesError::Io(io::Error::other(
            "Scopes configuration is outside the project",
        )));
    }
    Ok(file)
}

pub(crate) fn read_source(path: &Path) -> Result<Option<String>, ScopesError> {
    match read_bounded(path, MAX_CONFIG_BYTES as u64) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|error| ScopesError::Io(io::Error::new(io::ErrorKind::InvalidData, error))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ScopesError::Io(error)),
    }
}

pub(crate) fn parse_scopes(file: &str, source: &str) -> Result<Vec<LoadedScope>, ConfigError> {
    Config { file, source }.parse()
}

struct Config<'a> {
    file: &'a str,
    source: &'a str,
}

impl Config<'_> {
    fn parse(&self) -> Result<Vec<LoadedScope>, ConfigError> {
        let value = jsonc::parse(self.file, self.source)?;
        let object = value
            .as_object()
            .ok_or_else(|| self.error(&value, "Expected a scopes configuration object"))?;
        let mut scopes = None;
        for property in &object.properties {
            match property.name.as_str() {
                "scopes" if scopes.is_none() => scopes = Some(&property.value),
                "scopes" => return Err(self.error(&property.name, "Duplicate key 'scopes'")),
                key => {
                    return Err(
                        self.error(&property.name, format!("Unknown configuration key '{key}'"))
                    );
                }
            }
        }
        let scopes = scopes.ok_or_else(|| self.error(&value, "Missing key 'scopes'"))?;
        let array = scopes
            .as_array()
            .ok_or_else(|| self.error(scopes, "Expected an array"))?;
        let mut names = HashSet::new();
        let scopes: Vec<_> = array
            .elements
            .iter()
            .map(|value| self.scope(value, &mut names))
            .collect::<Result<_, _>>()?;
        Ok(scopes
            .into_iter()
            .map(|scope| LoadedScope {
                matcher: Matcher::new(&scope.pattern).map(Arc::new),
                scope,
            })
            .collect())
    }

    fn scope(&self, value: &Value<'_>, names: &mut HashSet<String>) -> Result<Scope, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a scope object"))?;
        let mut name = None;
        let mut pattern = None;
        for property in &object.properties {
            let field = &property.value;
            match property.name.as_str() {
                "name" if name.is_none() => name = Some((self.string(field)?, field)),
                "pattern" if pattern.is_none() => pattern = Some(self.string(field)?),
                key @ ("name" | "pattern") => {
                    return Err(self.error(&property.name, format!("Duplicate key '{key}'")));
                }
                key => return Err(self.error(&property.name, format!("Unknown scope key '{key}'"))),
            }
        }
        let (name, at) = name.ok_or_else(|| self.error(value, "Missing key 'name'"))?;
        let pattern = pattern.ok_or_else(|| self.error(value, "Missing key 'pattern'"))?;
        if name.trim().is_empty() {
            return Err(self.error(at, "Scope name cannot be empty"));
        }
        if BuiltIn::ALL.iter().any(|scope| scope.label() == name) {
            return Err(self.error(at, format!("Scope name '{name}' is reserved")));
        }
        if !names.insert(name.clone()) {
            return Err(self.error(at, format!("Duplicate scope name '{name}'")));
        }
        Ok(Scope { name, pattern })
    }

    fn string(&self, value: &Value<'_>) -> Result<String, ConfigError> {
        value
            .as_string_lit()
            .map(|string| string.value.to_string())
            .ok_or_else(|| self.error(value, "Expected a string"))
    }

    fn error(&self, at: &impl Ranged, message: impl Into<String>) -> ConfigError {
        ConfigError::at(self.file, self.source, at.start(), message)
    }
}
