use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{self, Read},
    marker::PhantomData,
    path::{Component, Path, PathBuf, is_separator},
};

use nodejs_semver::Range;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};

use crate::{PluginId, Version};

pub const MANIFEST_FILE: &str = "fogbow-plugin.json";
const LEGACY_MANIFEST_FILE: &str = "tempest-plugin.json";
const LEGACY_PUBLISHER: &str = "tempest";
const MAX_JSON_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    User,
    Bundled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    Notifications,
}

impl Capability {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "notifications" => Some(Self::Notifications),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub id: PluginId,
    pub version: Version,
    pub name: String,
    pub description: Option<String>,
    pub engine: String,
    pub main: Option<Main>,
    pub capabilities: BTreeSet<Capability>,
    pub contributes: Contributes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Main {
    pub command: PathBuf,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contributes {
    pub themes: Vec<Theme>,
    pub grammars: Vec<Grammar>,
    pub language_servers: Vec<LanguageServer>,
    pub commands: Vec<Command>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grammar {
    pub language: String,
    pub extensions: Vec<String>,
    pub path: PathBuf,
    pub highlights: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageServer {
    pub id: String,
    pub languages: Vec<String>,
    pub command: PathBuf,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContributionKind {
    Themes,
    Grammars,
    LanguageServers,
    Commands,
}

impl fmt::Display for ContributionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Themes => "themes",
            Self::Grammars => "grammars",
            Self::LanguageServers => "languageServers",
            Self::Commands => "commands",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Unreadable(io::ErrorKind),
    Parse {
        line: usize,
        column: usize,
    },
    BadId,
    IdMismatch,
    ReservedId,
    DuplicateId,
    BadVersion,
    BadEngineRange,
    IncompatibleEngine,
    UnknownCapability(String),
    MainNotExecutable,
    BadContribution {
        kind: ContributionKind,
        index: usize,
        reason: String,
    },
    PathOutsidePlugin {
        path: String,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(kind) => write!(f, "Could not read plugin manifest ({kind})"),
            Self::Parse { line, column } => {
                write!(f, "Invalid plugin manifest at line {line}, column {column}")
            }
            Self::BadId => f.write_str("Invalid plugin id"),
            Self::IdMismatch => f.write_str("Plugin id must match the directory name"),
            Self::ReservedId => write!(
                f,
                "The fogbow and {LEGACY_PUBLISHER} publishers are reserved for bundled plugins",
            ),
            Self::DuplicateId => f.write_str("Duplicate plugin id"),
            Self::BadVersion => f.write_str("Invalid plugin version"),
            Self::BadEngineRange => f.write_str("Invalid Fogbow engine range"),
            Self::IncompatibleEngine => {
                f.write_str("Plugin is incompatible with this Fogbow version")
            }
            Self::UnknownCapability(capability) => {
                write!(f, "Unknown plugin capability {capability:?}")
            }
            Self::MainNotExecutable => {
                f.write_str("Plugin main must be an executable regular file")
            }
            Self::BadContribution {
                kind,
                index,
                reason,
            } => {
                write!(f, "Invalid {kind}[{index}] contribution: {reason}")
            }
            Self::PathOutsidePlugin { path } => {
                write!(f, "Invalid path within the plugin: {path:?}")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Reads the current manifest, falling back to the legacy filename when absent.
    pub fn load(root: &Path, source: Source, engine: &Version) -> Result<Self, Vec<ManifestError>> {
        let unreadable = |error: io::Error| vec![ManifestError::Unreadable(error.kind())];
        let root = root.canonicalize().map_err(unreadable)?;
        let current = root.join(MANIFEST_FILE);
        let path = match current.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                root.join(LEGACY_MANIFEST_FILE)
            }
            Err(error) => return Err(unreadable(error)),
            Ok(_) => current,
        };
        let bytes = read_json(&path).map_err(unreadable)?;
        let JsonObject(raw): JsonObject<RawManifest> =
            serde_json::from_slice(&bytes).map_err(|error| {
                vec![ManifestError::Parse {
                    line: error.line(),
                    column: error.column(),
                }]
            })?;

        let mut errors = Vec::new();
        let id = record_error(
            PluginId::parse(&raw.id).ok_or(ManifestError::BadId),
            &mut errors,
        );
        if source == Source::User
            && id
                .as_ref()
                .is_some_and(|id| matches!(id.publisher(), "fogbow" | LEGACY_PUBLISHER))
        {
            errors.push(ManifestError::ReservedId);
        }
        let version = record_error(
            Version::parse(&raw.version).ok_or(ManifestError::BadVersion),
            &mut errors,
        );
        let RawEngines { fogbow: range } = raw.engines.0;
        match Range::parse(&range) {
            Ok(parsed) if !range.trim().is_empty() => {
                if !engine.satisfies(&parsed) {
                    errors.push(ManifestError::IncompatibleEngine);
                }
            }
            _ => errors.push(ManifestError::BadEngineRange),
        }
        let capabilities = raw
            .capabilities
            .into_iter()
            .filter_map(|name| {
                record_error(
                    Capability::parse(&name).ok_or(ManifestError::UnknownCapability(name)),
                    &mut errors,
                )
            })
            .collect();
        let main = raw
            .main
            .and_then(|JsonObject(main)| record_error(main.validate(&root), &mut errors));
        let contributes = raw.contributes.0.validate(&root, id.as_ref(), &mut errors);

        match (id, version) {
            (Some(id), Some(version)) if errors.is_empty() => Ok(Self {
                id,
                version,
                name: raw.name,
                description: raw.description,
                engine: range,
                main,
                capabilities,
                contributes,
            }),
            _ => Err(errors),
        }
    }
}

// Derived struct deserializers accept positional arrays as well as named fields.
#[derive(Default)]
struct JsonObject<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for JsonObject<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = JsonObject<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(JsonObject)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawManifest {
    id: String,
    version: String,
    name: String,
    description: Option<String>,
    engines: JsonObject<RawEngines>,
    main: Option<JsonObject<RawMain>>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    contributes: JsonObject<RawContributes>,
}

struct RawEngines {
    fogbow: String,
}

impl<'de> Deserialize<'de> for RawEngines {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        use serde_json::Value;

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Keys {
            #[serde(default, deserialize_with = "present")]
            fogbow: Option<Value>,
            #[serde(rename = "tempest")] // Engine key under the former name.
            legacy: Option<Value>,
        }

        fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
            Value::deserialize(deserializer).map(Some)
        }

        let keys = Keys::deserialize(deserializer)?;
        let range = keys
            .fogbow
            .or(keys.legacy)
            .ok_or_else(|| D::Error::missing_field("fogbow"))?;
        Ok(Self {
            fogbow: String::deserialize(range).map_err(D::Error::custom)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawMain {
    command: String,
    args: Vec<String>,
}

impl RawMain {
    fn validate(self, root: &Path) -> Result<Main, ManifestError> {
        let (command, metadata) =
            contained_file(root, &self.command, || ManifestError::MainNotExecutable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(ManifestError::MainNotExecutable);
            }
        }
        #[cfg(not(unix))]
        let _ = metadata;

        Ok(Main {
            command,
            args: self.args,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct RawContributes {
    themes: Vec<JsonObject<RawTheme>>,
    grammars: Vec<JsonObject<RawGrammar>>,
    language_servers: Vec<JsonObject<RawLanguageServer>>,
    commands: Vec<JsonObject<RawCommand>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawTheme {
    id: String,
    label: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawGrammar {
    language: String,
    extensions: Vec<String>,
    path: String,
    highlights: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawLanguageServer {
    id: String,
    languages: Vec<String>,
    command: String,
    args: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawCommand {
    id: String,
    title: String,
}

impl RawContributes {
    fn validate(
        self,
        root: &Path,
        id: Option<&PluginId>,
        errors: &mut Vec<ManifestError>,
    ) -> Contributes {
        let mut contributes = Contributes::default();
        for (index, JsonObject(theme)) in self.themes.into_iter().enumerate() {
            let kind = ContributionKind::Themes;
            let Some(path) =
                record_error(contribution_file(root, &theme.path, kind, index), errors)
            else {
                continue;
            };
            let bytes = match read_json(&path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(bad_contribution(kind, index, &error.to_string()));
                    continue;
                }
            };
            if serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes).is_err()
            {
                errors.push(bad_contribution(kind, index, "theme must be a JSON object"));
                continue;
            }
            contributes.themes.push(Theme {
                id: theme.id,
                label: theme.label,
                path,
            });
        }
        for (index, JsonObject(grammar)) in self.grammars.into_iter().enumerate() {
            let kind = ContributionKind::Grammars;
            let path = record_error(contribution_file(root, &grammar.path, kind, index), errors);
            let highlights = grammar
                .highlights
                .as_deref()
                .map(|path| contribution_file(root, path, kind, index))
                .transpose();
            let highlights = record_error(highlights, errors);
            if let (Some(path), Some(highlights)) = (path, highlights) {
                contributes.grammars.push(Grammar {
                    language: grammar.language,
                    extensions: grammar.extensions,
                    path,
                    highlights,
                });
            }
        }
        for (index, JsonObject(server)) in self.language_servers.into_iter().enumerate() {
            let kind = ContributionKind::LanguageServers;
            if let Some(command) = record_error(
                contribution_file(root, &server.command, kind, index),
                errors,
            ) {
                contributes.language_servers.push(LanguageServer {
                    id: server.id,
                    languages: server.languages,
                    command,
                    args: server.args,
                });
            }
        }
        if let Some(id) = id {
            let prefix = format!("{id}.");
            for (index, JsonObject(command)) in self.commands.into_iter().enumerate() {
                if command.id.starts_with(&prefix) {
                    contributes.commands.push(Command {
                        id: command.id,
                        title: command.title,
                    });
                } else {
                    errors.push(bad_contribution(
                        ContributionKind::Commands,
                        index,
                        "command id must start with the plugin id followed by a dot",
                    ));
                }
            }
        }
        contributes
    }
}

pub(crate) fn read_json(path: &Path) -> io::Result<Vec<u8>> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "JSON exceeds 1 MiB",
        ));
    }
    Ok(bytes)
}

fn contained_file(
    root: &Path,
    raw: &str,
    unavailable: impl FnOnce() -> ManifestError,
) -> Result<(PathBuf, fs::Metadata), ManifestError> {
    let outside = || ManifestError::PathOutsidePlugin {
        path: raw.to_owned(),
    };
    let path = Path::new(raw);
    if raw.is_empty()
        || raw.split(is_separator).any(|part| part == ".")
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(outside());
    }
    if let Ok(canonical) = root.join(path).canonicalize() {
        if !canonical.starts_with(root) {
            return Err(outside());
        }
        if let Ok(metadata) = canonical.metadata()
            && metadata.is_file()
        {
            return Ok((canonical, metadata));
        }
    }
    Err(unavailable())
}

fn contribution_file(
    root: &Path,
    path: &str,
    kind: ContributionKind,
    index: usize,
) -> Result<PathBuf, ManifestError> {
    contained_file(root, path, || {
        bad_contribution(kind, index, "path must name an existing regular file")
    })
    .map(|(path, _)| path)
}

fn bad_contribution(kind: ContributionKind, index: usize, reason: &str) -> ManifestError {
    ManifestError::BadContribution {
        kind,
        index,
        reason: reason.to_owned(),
    }
}

fn record_error<T>(result: Result<T, ManifestError>, errors: &mut Vec<ManifestError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            errors.push(error);
            None
        }
    }
}
