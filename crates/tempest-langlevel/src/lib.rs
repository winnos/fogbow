//! Project JavaScript language levels and folder overrides.

mod config;
mod write;

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use tempest_project::jsonc::ConfigError;

pub use write::{set_folder_level, set_project_level};

/// Project-relative path to the language-level configuration.
pub const CONFIG_PATH: &str = ".tempest/language-level.json";

/// The supported JavaScript levels, ordered from oldest to newest.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Level {
    Es5_1,
    Es6,
    Latest,
}

impl Level {
    /// The level's spelling in the project configuration.
    pub fn name(self) -> &'static str {
        match self {
            Self::Es5_1 => "es5.1",
            Self::Es6 => "es6",
            Self::Latest => "latest",
        }
    }

    /// Convert a configuration name to a level.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "es5.1" => Some(Self::Es5_1),
            "es6" => Some(Self::Es6),
            "latest" => Some(Self::Latest),
            _ => None,
        }
    }

    /// Adjust a configured level when the caller detects JSX in the source.
    /// The boolean tells the caller whether to report an upgrade.
    pub fn with_jsx(self) -> (Self, bool) {
        match self {
            Self::Es5_1 => (Self::Es6, true),
            level => (level, false),
        }
    }
}

/// The setting that supplied a document's configured level.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Source {
    Default,
    Project,
    Folder(PathBuf),
}

/// The configured and effective language levels for a document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolution {
    pub configured: Level,
    pub effective: Level,
    pub source: Source,
    pub jsx_upgraded: bool,
}

/// An invalid path, an I/O failure, or a configuration diagnostic.
#[derive(Debug)]
pub enum LangLevelError {
    OutsideProject,
    InvalidFolder(PathBuf),
    Io(io::Error),
    Config(ConfigError),
}

impl fmt::Display for LangLevelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideProject => f.write_str("Path is outside the project"),
            Self::InvalidFolder(path) => write!(f, "Invalid folder '{}'", path.display()),
            Self::Io(error) => error.fmt(f),
            Self::Config(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LangLevelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OutsideProject | Self::InvalidFolder(_) => None,
            Self::Io(error) => Some(error),
            Self::Config(error) => Some(error),
        }
    }
}

impl From<io::Error> for LangLevelError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Project settings that an LSP consumer can reuse across documents.
#[derive(Debug)]
pub struct LanguageLevels {
    root: PathBuf,
    settings: config::Settings,
}

impl LanguageLevels {
    /// Read the local settings once per project and reload when the file changes.
    pub fn load(project_root: &Path) -> Result<Self, LangLevelError> {
        let root = project_root.canonicalize()?;
        let settings = config::read(&root)?;
        Ok(Self { root, settings })
    }

    /// Resolve a document's absolute path, including one that has yet to be saved.
    /// Folder overrides match against the path relative to the canonical root.
    pub fn resolve(&self, file: &Path) -> Result<Resolution, LangLevelError> {
        let path = config::confined_path(&self.root, file)?;
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| LangLevelError::OutsideProject)?;
        let folder = relative.parent().and_then(|parent| {
            parent
                .ancestors()
                .find_map(|dir| self.settings.folders.get(dir).map(|level| (dir, *level)))
        });
        let (configured, source) = match folder {
            Some((dir, level)) => (level, Source::Folder(dir.to_owned())),
            None => match self.settings.level {
                Some(level) => (level, Source::Project),
                None => (Level::Latest, Source::Default),
            },
        };
        let is_jsx = file
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsx") || ext.eq_ignore_ascii_case("tsx"));
        let (effective, jsx_upgraded) = if is_jsx {
            configured.with_jsx()
        } else {
            (configured, false)
        };
        Ok(Resolution {
            configured,
            effective,
            source,
            jsx_upgraded,
        })
    }
}
