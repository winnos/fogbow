use std::fmt;

use crate::secret::Secret;

pub struct Request {
    pub url: String,
    pub headers: Vec<(String, HeaderValue)>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("url", &"[redacted]")
            .field("headers", &self.headers)
            .finish()
    }
}

pub struct HeaderValue(Value);

enum Value {
    Plain(String),
    Secret(Secret),
}

impl HeaderValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Value::Plain(value.into()))
    }

    /// Returns the wire value. Implementations should keep it out of logs and errors.
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Value::Plain(value) => value,
            Value::Secret(value) => value.as_str(),
        }
    }

    pub(crate) fn bearer(token: &Secret) -> Self {
        Self(Value::Secret(Secret::new(format!(
            "Bearer {}",
            token.as_str()
        ))))
    }

    pub(crate) fn is_secret(&self) -> bool {
        matches!(self.0, Value::Secret(_))
    }
}

impl fmt::Debug for HeaderValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Value::Plain(value) => fmt::Debug::fmt(value, f),
            Value::Secret(value) => fmt::Debug::fmt(value, f),
        }
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug)]
pub enum TransportError {
    Timeout,
    Connect(String),
    Tls(String),
    Io(String),
    TooLarge,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("Registry request timed out"),
            Self::Connect(message) => write!(f, "Registry connection failed: {message}"),
            Self::Tls(message) => write!(f, "Registry TLS failed: {message}"),
            Self::Io(message) => write!(f, "Registry exchange failed: {message}"),
            Self::TooLarge => f.write_str("Registry response body exceeded 32 MiB"),
        }
    }
}

impl std::error::Error for TransportError {}

pub trait Transport: Send + Sync {
    /// Performs one exchange without following redirects.
    fn get(&self, request: &Request) -> Result<Response, TransportError>;

    /// Checks whether a completed response may still refresh the shared cache.
    fn check_enabled(&self) -> Result<(), TransportError> {
        Ok(())
    }
}
