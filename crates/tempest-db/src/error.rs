use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    SharedJson { line: usize, column: usize },
    PrivateJson { line: usize, column: usize },
    InvalidGitMarker,
    PrivateStoreInProject,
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
