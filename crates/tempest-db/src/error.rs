use std::{fmt, io};

use crate::QueryError;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    SharedJson { line: usize, column: usize },
    PrivateJson { line: usize, column: usize },
    InvalidGitMarker,
    PrivateStoreInProject,
    SafeMode,
    Untrusted,
    UnknownSource,
    CredentialsEndpointChanged,
    Unsupported,
    MissingSqlitePath,
    SqliteOpen,
    SqliteClose,
    PostgresConnect(Option<[u8; 5]>),
    MysqlConnect(Option<u16>),
    Query(QueryError),
    SessionClosed,
    SessionThreadPanicked,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::SharedJson { line, column } => {
                write!(f, "Invalid data sources at line {line}, column {column}")
            }
            Self::PrivateJson { line, column } => {
                write!(
                    f,
                    "Invalid private data sources at line {line}, column {column}"
                )
            }
            Self::InvalidGitMarker => f.write_str("Invalid Git marker"),
            Self::PrivateStoreInProject => {
                f.write_str("Private data sources must be outside the project")
            }
            Self::SafeMode => f.write_str("Database connections are disabled in Safe Mode"),
            Self::Untrusted => f.write_str("The project is not trusted"),
            Self::UnknownSource => f.write_str("Unknown data source"),
            Self::CredentialsEndpointChanged => {
                f.write_str("The database endpoint changed. Save credentials again")
            }
            Self::Unsupported => f.write_str("Unsupported database operation"),
            Self::MissingSqlitePath => f.write_str("The SQLite data source needs a file path"),
            Self::SqliteOpen => f.write_str("Could not open the SQLite database"),
            Self::SqliteClose => f.write_str("Could not close the SQLite database"),
            Self::PostgresConnect(Some(code)) => write!(
                f,
                "Could not connect to the PostgreSQL database (SQLSTATE {})",
                std::str::from_utf8(code).unwrap_or("unknown")
            ),
            Self::PostgresConnect(None) => {
                f.write_str("Could not connect to the PostgreSQL database")
            }
            Self::MysqlConnect(Some(code)) => {
                write!(f, "Could not connect to the MySQL database (code {code})")
            }
            Self::MysqlConnect(None) => f.write_str("Could not connect to the MySQL database"),
            Self::Query(error) => error.fmt(f),
            Self::SessionClosed => f.write_str("Database session closed"),
            Self::SessionThreadPanicked => f.write_str("Session thread panicked"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Error {
    pub(crate) fn shared_json(error: serde_json::Error) -> Self {
        Self::SharedJson {
            line: error.line(),
            column: error.column(),
        }
    }
}
