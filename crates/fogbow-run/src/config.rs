use std::{
    collections::HashSet,
    fmt, fs, io,
    path::{Component, Path, PathBuf},
};

use fogbow_project::{
    atomic,
    jsonc::{self, ConfigError, Ranged, Value},
    legacy::{CONFIG_DIR, check_config_write, config_file},
};
use serde::Serialize;

use crate::python::{PythonEntry, PythonLauncher, PythonRun, valid_module};

pub const CONFIG_PATH: &str = ".fogbow/run.json";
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
    JavaScriptDebug(Box<BrowserDebug>),
    Python(Box<PythonRun>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserDebug {
    pub browser: Browser,
    pub request: DebugRequest,
    pub url: Option<String>,
    pub web_root: PathBuf,
    pub before_launch: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Chrome,
    Edge,
}

pub use fogbow_dap::DEFAULT_BROWSER_ATTACH_PORT as DEFAULT_DEBUG_PORT;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DebugRequest {
    Launch,
    Attach { port: u16 },
}

impl BrowserDebug {
    pub const URL_ERROR: &str = "Enter an http or https URL";
    pub const PORT_ERROR: &str = "Enter a port from 1 to 65535";

    pub fn url_authority(url: &str) -> Option<&str> {
        let (scheme, rest) = url.split_once("://")?;
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || url.contains('\\')
            || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next()?;
        let host_port = authority.rsplit('@').next()?;
        let (host, port) = if let Some(ipv6) = host_port.strip_prefix('[') {
            let (host, suffix) = ipv6.split_once(']')?;
            host.parse::<std::net::Ipv6Addr>().ok()?;
            let port = if suffix.is_empty() {
                None
            } else {
                Some(suffix.strip_prefix(':')?)
            };
            (host, port)
        } else {
            host_port
                .split_once(':')
                .map_or((host_port, None), |(host, port)| (host, Some(port)))
        };
        if host.is_empty()
            || host.contains(['[', ']'])
            || port.is_some_and(|p| {
                p.is_empty()
                    || !p.bytes().all(|byte| byte.is_ascii_digit())
                    || p.parse::<u16>().is_err()
            })
        {
            return None;
        }
        Some(host_port)
    }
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
pub struct ConfigurationFile {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl ConfigurationFile {
    pub fn load(project_root: &Path) -> Result<(Vec<RunConfiguration>, Self), ConfigurationsError> {
        let root = project_root.canonicalize()?;
        let path = config_file(&root, CONFIG_PATH);
        let bytes = confined(&root, &path)
            .and_then(|target| read_configuration_file(&target))
            .map_err(|error| match error {
                ConfigurationsError::Io(error) => {
                    io::Error::new(error.kind(), format!("{}: {error}", path.display())).into()
                }
                error => error,
            })?;
        let Some(source) = bytes.as_deref() else {
            return Ok((Vec::new(), Self { path, bytes }));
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
        Ok((configurations, Self { path, bytes }))
    }

    /// Save only when the current file still matches the loaded bytes.
    pub fn save(
        &mut self,
        project_root: &Path,
        configurations: &[RunConfiguration],
    ) -> Result<(), ConfigurationsError> {
        *self = write_configurations(project_root, configurations, Some(self))?;
        Ok(())
    }
}

fn read_configuration_file(path: &Path) -> Result<Option<Vec<u8>>, ConfigurationsError> {
    match fogbow_project::read_bounded(path, MAX_CONFIG_BYTES) {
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
) -> Result<ConfigurationFile, ConfigurationsError> {
    let root = project_root.canonicalize()?;
    let path = root.join(CONFIG_PATH);
    let directory = confined(&root, &root.join(CONFIG_DIR))?;
    let destination = confined(&root, &path)?;
    check_config_write(&root, &directory)?;
    check_config_write(&root, &destination)?;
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
            Target::JavaScriptDebug(debug) => {
                let (request, port) = match debug.request {
                    DebugRequest::Launch => {
                        if debug.url.is_none() && debug.before_launch.is_none() {
                            return Err(invalid(BrowserDebug::URL_ERROR));
                        }
                        ("launch", None)
                    }
                    DebugRequest::Attach { port: 0 } => {
                        return Err(invalid(BrowserDebug::PORT_ERROR));
                    }
                    DebugRequest::Attach { port } => ("attach", Some(port)),
                };
                if debug
                    .url
                    .as_deref()
                    .is_some_and(|url| BrowserDebug::url_authority(url).is_none())
                {
                    return Err(invalid(BrowserDebug::URL_ERROR));
                }
                if debug
                    .before_launch
                    .as_deref()
                    .is_some_and(|name| !valid_name(name))
                {
                    return Err(invalid("Invalid beforeLaunch configuration name"));
                }
                OutputTarget::JavaScriptDebug {
                    browser: debug.browser,
                    request,
                    url: debug.url.as_deref(),
                    port,
                    web_root: relative_path(&root, &debug.web_root)?,
                    before_launch: debug.before_launch.as_deref(),
                }
            }
            Target::Python(run) => {
                let (script, module) = match &run.entry {
                    PythonEntry::Script(path) => {
                        confined(&root, path).map_err(|_| invalid("Invalid Python 'script'"))?;
                        (Some(relative_path(&root, path)?), None)
                    }
                    PythonEntry::Module(module) if valid_module(module) => {
                        (None, Some(module.as_str()))
                    }
                    PythonEntry::Module(_) => return Err(invalid("Invalid Python 'module'")),
                };
                if run.args.iter().any(|arg| arg.contains('\0')) {
                    return Err(invalid("Invalid Python 'args'"));
                }
                confined(&root, &run.cwd).map_err(|_| invalid("Invalid Python 'cwd'"))?;
                OutputTarget::Python {
                    script,
                    module,
                    args: &run.args,
                    cwd: relative_path(&root, &run.cwd)?,
                    launcher: run.launcher,
                }
            }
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
    fs::create_dir_all(&directory)?;
    let lock = fs::File::open(directory)?;
    lock.lock()?;
    if let Some(expected) = expected {
        let current = config_file(&root, CONFIG_PATH);
        if current != expected.path
            || read_configuration_file(&confined(&root, &current)?)? != expected.bytes
        {
            let file = expected.path.strip_prefix(&root).unwrap_or(&expected.path);
            return Err(io::Error::other(format!(
                "{} changed on disk. Reopen Run Configurations before saving.",
                file.display(),
            ))
            .into());
        }
    }
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing configuration parent directory"))?;
    fs::create_dir_all(parent)?;
    atomic::write(&destination, &bytes)?;
    Ok(ConfigurationFile {
        path,
        bytes: Some(bytes),
    })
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
                "javascript-debug" => {
                    Target::JavaScriptDebug(Box::new(self.browser_debug(root, entry)?))
                }
                "python" => Target::Python(Box::new(self.python_run(root, entry)?)),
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
        self.optional(value, key)?
            .ok_or_else(|| self.error(value, format!("Missing '{key}'")))
    }

    fn optional<'a>(
        &self,
        value: &'a Value<'_>,
        key: &str,
    ) -> Result<Option<&'a Value<'a>>, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a configuration object"))?;
        let mut matches = object
            .properties
            .iter()
            .filter(|property| property.name.as_str() == key);
        let property = matches.next();
        if let Some(duplicate) = matches.next() {
            return Err(self.error(&duplicate.name, format!("Duplicate '{key}'")));
        }
        Ok(property.map(|property| &property.value))
    }

    fn browser_debug(&self, root: &Path, entry: &Value<'_>) -> Result<BrowserDebug, ConfigError> {
        let browser = self.field(entry, "browser")?;
        let browser = match self.string(browser)? {
            "chrome" => Browser::Chrome,
            "edge" => Browser::Edge,
            _ => return Err(self.error(browser, "Unknown browser")),
        };
        let url = self
            .optional(entry, "url")?
            .map(|value| {
                let url = self.string(value)?;
                BrowserDebug::url_authority(url)
                    .map(|_| url.to_owned())
                    .ok_or_else(|| self.error(value, BrowserDebug::URL_ERROR))
            })
            .transpose()?;
        let before_launch = self
            .optional(entry, "beforeLaunch")?
            .map(|value| {
                let name = self.string(value)?;
                if !valid_name(name) {
                    return Err(self.error(value, "Invalid beforeLaunch configuration name"));
                }
                Ok(name.to_owned())
            })
            .transpose()?;
        let port = self.optional(entry, "port")?;
        let request = self.field(entry, "request")?;
        let request = match self.string(request)? {
            "launch" => {
                if let Some(port) = port {
                    return Err(self.error(port, "Port is only supported for attach"));
                }
                if url.is_none() && before_launch.is_none() {
                    return Err(self.error(request, BrowserDebug::URL_ERROR));
                }
                DebugRequest::Launch
            }
            "attach" => DebugRequest::Attach {
                port: match port {
                    Some(value) => value
                        .as_number_lit()
                        .and_then(|number| number.value.parse::<u16>().ok())
                        .filter(|&port| port != 0)
                        .ok_or_else(|| self.error(value, BrowserDebug::PORT_ERROR))?,
                    None => DEFAULT_DEBUG_PORT,
                },
            },
            _ => return Err(self.error(request, "Unknown debug request")),
        };
        let web_root = match self.optional(entry, "webRoot")? {
            Some(value) => self.path(root, value)?,
            None => root.to_owned(),
        };
        Ok(BrowserDebug {
            browser,
            request,
            url,
            web_root,
            before_launch,
        })
    }

    fn python_run(&self, root: &Path, entry: &Value<'_>) -> Result<PythonRun, ConfigError> {
        let path = |value, key| {
            let invalid = || self.error(value, format!("Expected a project-relative '{key}' path"));
            let path = project_relative(self.string(value).map_err(|_| invalid())?)
                .map(|path| root.join(path))
                .ok_or_else(invalid)?;
            confined(root, &path).map_err(|_| invalid())?;
            Ok(path)
        };
        let target = match (
            self.optional(entry, "script")?,
            self.optional(entry, "module")?,
        ) {
            (Some(script), None) => PythonEntry::Script(path(script, "script")?),
            (None, Some(module)) => {
                let invalid = || self.error(module, "Expected dotted identifiers in 'module'");
                let name = self.string(module).map_err(|_| invalid())?;
                if !valid_module(name) {
                    return Err(invalid());
                }
                PythonEntry::Module(name.to_owned())
            }
            _ => return Err(self.error(entry, "Expected exactly one of 'script' or 'module'")),
        };
        let args = self.field(entry, "args")?;
        let args = args
            .as_array()
            .ok_or_else(|| self.error(args, "Expected an 'args' array"))?
            .elements
            .iter()
            .map(|arg| {
                let invalid = || self.error(arg, "Expected strings without NUL in 'args'");
                let text = self.string(arg).map_err(|_| invalid())?;
                if text.contains('\0') {
                    return Err(invalid());
                }
                Ok(text.to_owned())
            })
            .collect::<Result<_, _>>()?;
        let launcher = self.field(entry, "launcher")?;
        let invalid_launcher =
            || self.error(launcher, "Expected 'interpreter' or 'uv' in 'launcher'");
        let launcher = match self.string(launcher).map_err(|_| invalid_launcher())? {
            "interpreter" => PythonLauncher::Interpreter,
            "uv" => PythonLauncher::Uv,
            _ => return Err(invalid_launcher()),
        };
        Ok(PythonRun {
            entry: target,
            args,
            cwd: path(self.field(entry, "cwd")?, "cwd")?,
            launcher,
            interpreter: None,
        })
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

pub fn project_relative(text: &str) -> Option<&Path> {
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
    let path = fogbow_project::resolve_path(path)?;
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
    Script {
        package: String,
        script: &'a str,
    },
    Command {
        command: &'a str,
        cwd: String,
    },
    #[serde(rename = "javascript-debug")]
    JavaScriptDebug {
        browser: Browser,
        request: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        #[serde(rename = "webRoot")]
        web_root: String,
        #[serde(rename = "beforeLaunch", skip_serializing_if = "Option::is_none")]
        before_launch: Option<&'a str>,
    },
    Python {
        #[serde(skip_serializing_if = "Option::is_none")]
        script: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        module: Option<&'a str>,
        args: &'a [String],
        cwd: String,
        launcher: PythonLauncher,
    },
}
