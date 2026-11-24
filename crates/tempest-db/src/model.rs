use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryError {
    Sqlite(Option<i32>),
    InvalidText,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(Some(code)) => write!(f, "SQLite statement failed with code {code}"),
            Self::Sqlite(None) => f.write_str("SQLite statement failed"),
            Self::InvalidText => f.write_str("The database returned invalid UTF-8 text"),
        }
    }
}

impl std::error::Error for QueryError {}
