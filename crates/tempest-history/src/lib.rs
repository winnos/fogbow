//! Local file history for Tempest.

mod retention;
mod store;

mod events;
mod worker;

pub use store::HistoryStore;

pub use events::{Capture, Event, EventKind, FileRevision, ProjectHistory};
pub use worker::{Expected, ExternalChange, Worker};

use serde::{Deserialize, Serialize};
use std::{fmt, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    pub max_age_days: u32,
    pub max_total_bytes: u64,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            max_age_days: 7,
            max_total_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Revision {
    pub id: u64,
    pub saved_at_ms: u64,
    pub len: u64,
}

/// One side of a local history diff.
pub enum Side<'a> {
    Revision(u64),
    Content(&'a [u8]),
}

#[derive(Debug)]
pub enum HistoryError {
    Io(io::Error),
    Corrupt(String),
    NoSuchRevision,
    Binary,
    TooLarge,
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "local history: {error}"),
            Self::Corrupt(detail) => write!(f, "corrupt local history: {detail}"),
            Self::NoSuchRevision => f.write_str("no such local history revision"),
            Self::TooLarge => f.write_str("current file is too large to snapshot before restore"),
            Self::Binary => f.write_str("cannot diff binary content"),
        }
    }
}

impl std::error::Error for HistoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for HistoryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
