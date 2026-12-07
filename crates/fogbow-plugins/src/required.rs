use std::{
    collections::BTreeSet,
    fmt, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{Enablement, PluginId, Registry, manifest::read_json};

pub const REQUIRED_FILE: &str = ".fogbow/plugins.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    NotInstalled {
        id: PluginId,
    },
    Disabled {
        id: PluginId,
        reason: DisabledReason,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisabledReason {
    User,
    Crashed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequiredError {
    Unreadable {
        file: PathBuf,
        kind: io::ErrorKind,
    },
    Parse {
        file: PathBuf,
        line: usize,
        column: usize,
    },
    BadId {
        file: PathBuf,
        index: usize,
        text: String,
    },
}

impl fmt::Display for RequiredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { file, kind } => write!(f, "Cannot read {}: {kind}", file.display()),
            Self::Parse { file, line, column } => {
                write!(
                    f,
                    "Invalid {} at line {line}, column {column}",
                    file.display()
                )
            }
            Self::BadId { file, index, text } => {
                write!(
                    f,
                    "Invalid plugin id in {} at required[{index}]: {text:?}",
                    file.display()
                )
            }
        }
    }
}

impl std::error::Error for RequiredError {}

// The externally tagged form requires an object with exactly one field.
#[derive(Deserialize)]
enum RequiredFile {
    #[serde(rename = "required")]
    Required(Vec<String>),
}

/// Compare the project's required IDs with an existing registry, in file order.
pub fn suggestions(project_root: &Path, registry: &Registry) -> (Vec<Notice>, Vec<RequiredError>) {
    let path = fogbow_project::legacy::config_file(project_root, REQUIRED_FILE);
    let file = path.strip_prefix(project_root).unwrap_or(&path).to_owned();
    let bytes = match read_json(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (vec![], vec![]),
        Err(error) => {
            return (
                vec![],
                vec![RequiredError::Unreadable {
                    file,
                    kind: error.kind(),
                }],
            );
        }
    };
    let required = match serde_json::from_slice(&bytes) {
        Ok(RequiredFile::Required(required)) => required,
        Err(error) => {
            return (
                vec![],
                vec![RequiredError::Parse {
                    file,
                    line: error.line(),
                    column: error.column(),
                }],
            );
        }
    };

    let mut seen = BTreeSet::new();
    let mut notices = Vec::new();
    let mut errors = Vec::new();
    for (index, text) in required.into_iter().enumerate() {
        let Some(id) = PluginId::parse(&text) else {
            errors.push(RequiredError::BadId {
                file: file.clone(),
                index,
                text,
            });
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let notice = match registry.get(&id).map(|plugin| plugin.enablement) {
            None => Notice::NotInstalled { id },
            Some(Enablement::Enabled) => continue,
            Some(Enablement::Disabled) => Notice::Disabled {
                id,
                reason: DisabledReason::User,
            },
            Some(Enablement::CrashDisabled) => Notice::Disabled {
                id,
                reason: DisabledReason::Crashed,
            },
        };
        notices.push(notice);
    }
    (notices, errors)
}
