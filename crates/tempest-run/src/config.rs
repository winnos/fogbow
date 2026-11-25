use std::{
    collections::HashSet,
    fmt, fs, io,
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use tempest_project::{
    atomic,
    jsonc::{self, ConfigError, Ranged, Value},
};

pub const CONFIG_PATH: &str = ".tempest/run.json";
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunConfiguration {
    pub name: String,
    pub target: Target,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Script {
        package_dir: PathBuf,
        script: String,
    },
    Command {
        line: String,
        cwd: PathBuf,
    },
}

#[derive(Debug)]
pub enum ConfigurationsError {
    Config(ConfigError),
    Io(io::Error),
    OutsideProject,
}

impl fmt::Display for ConfigurationsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::OutsideProject => f.write_str("Run configuration path is outside the project"),
        }
    }
}

impl std::error::Error for ConfigurationsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::OutsideProject => None,
        }
    }
}

impl From<io::Error> for ConfigurationsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Read project configurations without modifying the file or requiring trust.
pub fn load_configurations(
    project_root: &Path,
) -> Result<Vec<RunConfiguration>, ConfigurationsError> {
    ConfigurationFile::load(project_root).map(|(configurations, _)| configurations)
}

/// The exact bytes observed during a successful configuration load.
pub struct ConfigurationFile(Option<Vec<u8>>);

impl ConfigurationFile {
    pub fn load(project_root: &Path) -> Result<(Vec<RunConfiguration>, Self), ConfigurationsError> {
        let root = project_root.canonicalize()?;
        let path = root.join(CONFIG_PATH);
        let bytes = read_configuration_file(&confined(&root, &path)?)?;
        let Some(source) = bytes.as_deref() else {
            return Ok((Vec::new(), Self(bytes)));
        };
        let file = path.to_string_lossy();
        let source = std::str::from_utf8(source).map_err(|error| {
            let offset = error.valid_up_to();
            let prefix = String::from_utf8_lossy(&source[..offset]);
            ConfigurationsError::Config(ConfigError::at(&file, &prefix, offset, "Expected UTF-8"))
        })?;
        let configurations = Config {
            file: &file,
            source,
        }
        .parse(&root)
        .map_err(ConfigurationsError::Config)?;
        Ok((configurations, Self(bytes)))
    }

    /// Save only when the current file still matches the loaded bytes.
    pub fn save(
        &mut self,
        project_root: &Path,
        configurations: &[RunConfiguration],
    ) -> Result<(), ConfigurationsError> {
        let bytes = write_configurations(project_root, configurations, Some(self))?;
        self.0 = Some(bytes);
        Ok(())
    }
}

fn read_configuration_file(path: &Path) -> Result<Option<Vec<u8>>, ConfigurationsError> {
    match tempest_project::read_bounded(path, MAX_CONFIG_BYTES) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Atomically replace the configuration file with plain JSON, discarding JSONC comments.
pub fn save_configurations(
    project_root: &Path,
    configurations: &[RunConfiguration],
) -> Result<(), ConfigurationsError> {
    write_configurations(project_root, configurations, None).map(drop)
}

fn write_configurations(
    project_root: &Path,
    configurations: &[RunConfiguration],
    expected: Option<&ConfigurationFile>,
) -> Result<Vec<u8>, ConfigurationsError> {
    let root = project_root.canonicalize()?;
    let path = root.join(CONFIG_PATH);
    let directory = confined(&root, &root.join(".tempest"))?;
    let destination = confined(&root, &path)?;
    let file = path.to_string_lossy();
    let invalid = |message| ConfigurationsError::Config(ConfigError::at(&file, "", 0, message));
    let mut names = HashSet::new();
    let mut entries = Vec::new();
    for configuration in configurations {
        let name = configuration.name.as_str();
        if !valid_name(name) {
            return Err(invalid("Invalid configuration name"));
        }
        if !names.insert(name) {
            return Err(invalid("Duplicate configuration name"));
        }
        let target = match &configuration.target {
            Target::Script {
                package_dir,
                script,
            } => OutputTarget::Script {
                package: relative_path(&root, package_dir)?,
                script,
            },
            Target::Command { line, cwd } => OutputTarget::Command {
                command: line,
                cwd: relative_path(&root, cwd)?,
            },
        };
        entries.push(OutputEntry { name, target });
    }
    let mut bytes = serde_json::to_vec_pretty(&Output {
        configurations: entries,
    })
    .map_err(io::Error::from)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(invalid("Configuration exceeds 1 MiB"));
    }
    fs::create_dir_all(directory)?;
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing configuration parent directory"))?;
    fs::create_dir_all(parent)?;
    if let Some(expected) = expected
        && read_configuration_file(&destination)? != expected.0
    {
        return Err(io::Error::other(
            ".tempest/run.json changed on disk. Reopen Run Configurations before saving.",
        )
        .into());
    }
    atomic::write(&destination, &bytes)?;
    Ok(bytes)
}

struct Config<'a> {
    file: &'a str,
    source: &'a str,
}

impl Config<'_> {
    fn parse(&self, root: &Path) -> Result<Vec<RunConfiguration>, ConfigError> {
        let value = jsonc::parse(self.file, self.source)?;
        let list = self.field(&value, "configurations")?;
        let list = list
            .as_array()
            .ok_or_else(|| self.error(list, "Expected a configurations array"))?;
        let mut names = HashSet::new();
        let mut configurations = Vec::new();
        for entry in &list.elements {
            let name = self.field(entry, "name")?;
            let label = self.string(name)?;
            if !valid_name(label) {
                return Err(self.error(name, "Invalid configuration name"));
            }
            if !names.insert(label) {
                return Err(self.error(name, "Duplicate configuration name"));
            }
            let kind = self.field(entry, "type")?;
            let target = match self.string(kind)? {
                "script" => Target::Script {
                    package_dir: self.path(root, self.field(entry, "package")?)?,
                    script: self.string(self.field(entry, "script")?)?.to_owned(),
                },
                "command" => Target::Command {
                    line: self.string(self.field(entry, "command")?)?.to_owned(),
                    cwd: self.path(root, self.field(entry, "cwd")?)?,
                },
                _ => return Err(self.error(kind, "Unknown configuration type")),
            };
            configurations.push(RunConfiguration {
                name: label.to_owned(),
                target,
            });
        }
        Ok(configurations)
    }

    fn field<'a>(&self, value: &'a Value<'_>, key: &str) -> Result<&'a Value<'a>, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a configuration object"))?;
        let mut matches = object
            .properties
            .iter()
            .filter(|property| property.name.as_str() == key);
        let property = matches
            .next()
            .ok_or_else(|| self.error(value, format!("Missing '{key}'")))?;
        if let Some(duplicate) = matches.next() {
            return Err(self.error(&duplicate.name, format!("Duplicate '{key}'")));
        }
        Ok(&property.value)
    }

    fn string<'a>(&self, value: &'a Value<'_>) -> Result<&'a str, ConfigError> {
        value
            .as_string_lit()
            .map(|literal| literal.value.as_ref())
            .ok_or_else(|| self.error(value, "Expected a string"))
    }

    fn path(&self, root: &Path, value: &Value<'_>) -> Result<PathBuf, ConfigError> {
        let path = project_relative(self.string(value)?)
            .ok_or_else(|| self.error(value, "Expected a project-relative path"))?;
        Ok(root.join(path))
    }

    fn error(&self, at: &impl Ranged, message: impl Into<String>) -> ConfigError {
        ConfigError::at(self.file, self.source, at.range().start, message)
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn project_relative(text: &str) -> Option<&Path> {
    let path = Path::new(text);
    (!text.is_empty()
        && !text.contains(['\\', '\0'])
        && !text.as_bytes().get(1).is_some_and(|byte| *byte == b':')
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)))
    .then_some(path)
}

fn relative_path(root: &Path, path: &Path) -> Result<String, ConfigurationsError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ConfigurationsError::OutsideProject)?;
    let parts = relative.components().map(|part| part.as_os_str().to_str());
    let mut parts = parts.collect::<Option<Vec<_>>>().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a UTF-8 configuration path",
        )
    })?;
    if parts.is_empty() {
        parts.push(".");
    }
    let text = parts.join("/");
    project_relative(&text).ok_or(ConfigurationsError::OutsideProject)?;
    Ok(text)
}

fn confined(root: &Path, path: &Path) -> Result<PathBuf, ConfigurationsError> {
    let path = tempest_project::resolve_path(path)?;
    if !path.starts_with(root) {
        return Err(ConfigurationsError::OutsideProject);
    }
    Ok(path)
}

#[derive(Serialize)]
struct Output<'a> {
    configurations: Vec<OutputEntry<'a>>,
}

#[derive(Serialize)]
struct OutputEntry<'a> {
    name: &'a str,
    #[serde(flatten)]
    target: OutputTarget<'a>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum OutputTarget<'a> {
    Script { package: String, script: &'a str },
    Command { command: &'a str, cwd: String },
}
