use std::{collections::BTreeSet, fmt, fs, io, path::Path};

use serde::Deserialize;

use crate::{Enablement, PluginId, Registry};

pub const REQUIRED_FILE: &str = ".tempest/plugins.json";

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
    Unreadable(io::ErrorKind),
    Parse { line: usize, column: usize },
    BadId { index: usize, text: String },
}

impl fmt::Display for RequiredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(kind) => write!(f, "Cannot read {REQUIRED_FILE}: {kind}"),
            Self::Parse { line, column } => {
                write!(f, "Invalid {REQUIRED_FILE} at line {line}, column {column}")
            }
            Self::BadId { index, text } => {
                write!(f, "Invalid plugin id at required[{index}]: {text:?}")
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
    let path = project_root.join(REQUIRED_FILE);
    let bytes = match fs::metadata(&path).and_then(|metadata| {
        if metadata.is_file() {
            fs::read(&path)
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (vec![], vec![]),
        Err(error) => return (vec![], vec![RequiredError::Unreadable(error.kind())]),
    };
    let required = match serde_json::from_slice(&bytes) {
        Ok(RequiredFile::Required(required)) => required,
        Err(error) => {
            return (
                vec![],
                vec![RequiredError::Parse {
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
            errors.push(RequiredError::BadId { index, text });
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
