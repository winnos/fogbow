use std::{fmt, io};

use tempest_docker::DockerError;
use tempest_process::ProcessError;

use crate::PathError;

#[derive(Debug)]
pub enum InterpreterError {
    Invalid(String),
    Untrusted,
    Local,
    SshNotFound,
    ServiceNotRunning { project: String, service: String },
    AmbiguousService { project: String, service: String },
    Path(PathError),
    Docker(DockerError),
    Process(ProcessError),
    Io(io::Error),
}

impl fmt::Display for InterpreterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => f.write_str(reason),
            Self::Untrusted => f.write_str("project root is untrusted"),
            Self::Local => f.write_str("a local interpreter cannot spawn a remote command"),
            Self::SshNotFound => f.write_str("ssh was not found on PATH"),
            Self::ServiceNotRunning { project, service } => {
                write!(f, "Compose service {project}/{service} is not running")
            }
            Self::AmbiguousService { project, service } => {
                write!(
                    f,
                    "Compose service {project}/{service} has ambiguous replicas"
                )
            }
            Self::Path(error) => error.fmt(f),
            Self::Docker(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for InterpreterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Path(error) => Some(error),
            Self::Docker(error) => Some(error),
            Self::Process(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
