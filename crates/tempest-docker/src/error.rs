use std::{fmt, io};

#[derive(Debug)]
pub enum DockerError {
    Invalid(String),
    Untrusted,
    CliNotFound,
    Cli { code: Option<i32>, stderr: String },
    Connect(io::Error),
    Timeout,
    TunnelTimeout { stderr: String },
    UnsupportedApiVersion { major: u16, minor: u16 },
    Api { status: u16, message: String },
    AlreadyInState,
    NotFound(String),
    Conflict(String),
    ImageProgress(String),
    Decode(String),
    Process(tempest_process::ProcessError),
    Io(io::Error),
}

impl fmt::Display for DockerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Untrusted => f.write_str("The Docker tool requires a trusted project root"),
            Self::CliNotFound => f.write_str("Docker CLI was not found on PATH"),
            Self::Cli { code, stderr } => write!(f, "Docker CLI exited ({code:?}): {stderr}"),
            Self::Connect(error) => write!(f, "Docker connection failed: {error}"),
            Self::Timeout => f.write_str("Docker request timed out"),
            Self::TunnelTimeout { stderr } => write!(f, "Docker SSH tunnel timed out: {stderr}"),
            Self::UnsupportedApiVersion { major, minor } => write!(
                f,
                "Docker API version {major}.{minor} is below the supported minimum of 1.41"
            ),
            Self::Api { status, message } => write!(f, "Docker API returned {status}: {message}"),
            Self::AlreadyInState => f.write_str("The container is already in the requested state"),
            Self::NotFound(message) => write!(f, "Docker resource not found: {message}"),
            Self::Conflict(message) => {
                write!(f, "Docker operation conflicts with daemon state: {message}")
            }
            Self::ImageProgress(message) => write!(f, "Docker image operation failed: {message}"),
            Self::Decode(message) => write!(f, "Invalid Docker response: {message}"),
            Self::Process(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for DockerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) | Self::Io(error) => Some(error),
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}
