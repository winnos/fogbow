use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    SharedJson { line: usize, column: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::SharedJson { line, column } => {
                write!(f, "Invalid data sources at line {line}, column {column}")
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
