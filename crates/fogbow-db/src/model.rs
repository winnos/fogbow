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
    Postgres(Option<[u8; 5]>),
    Mysql(Option<u16>),
    InvalidText,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(Some(code)) => write!(f, "SQLite statement failed with code {code}"),
            Self::Sqlite(None) => f.write_str("SQLite statement failed"),
            Self::Postgres(Some(code)) => write!(
                f,
                "PostgreSQL statement failed with SQLSTATE {}",
                std::str::from_utf8(code).unwrap_or("unknown")
            ),
            Self::Postgres(None) => f.write_str("PostgreSQL statement failed"),
            Self::Mysql(Some(code)) => write!(f, "MySQL statement failed with code {code}"),
            Self::Mysql(None) => f.write_str("MySQL statement failed"),
            Self::InvalidText => f.write_str("The database returned invalid UTF-8 text"),
        }
    }
}

impl std::error::Error for QueryError {}
