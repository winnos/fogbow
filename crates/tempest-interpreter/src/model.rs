use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use crate::{Endpoint, InterpreterError, path_map::normalize_root};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interpreter {
    Local,
    Container {
        endpoint: Endpoint,
        container: String,
        remote_root: PathBuf,
        node: PathBuf,
    },
    Image {
        endpoint: Endpoint,
        image: String,
        remote_root: PathBuf,
    },
    Compose {
        endpoint: Endpoint,
        project: String,
        service: String,
        remote_root: PathBuf,
        node: PathBuf,
    },
    Ssh {
        destination: Endpoint,
        remote_root: PathBuf,
        node: PathBuf,
    },
}

impl Interpreter {
    /// Checks the configuration without contacting the host or filesystem.
    pub fn validate(&self) -> Result<(), InterpreterError> {
        match self {
            Self::Local => Ok(()),
            Self::Container {
                endpoint,
                container,
                remote_root,
                node,
            } => {
                validate_container(container)?;
                validate_docker_endpoint(endpoint)?;
                validate_root(remote_root)?;
                validate_node(node)
            }
            Self::Image {
                endpoint,
                image,
                remote_root,
            } => {
                require(
                    valid_name(image, b"_.-/:@"),
                    "invalid Docker image reference",
                )?;
                validate_docker_endpoint(endpoint)?;
                validate_root(remote_root)?;
                validate_mount_path(remote_root)
            }
            Self::Compose {
                endpoint,
                project,
                service,
                remote_root,
                node,
            } => {
                require(valid_name(project, b"_.-"), "invalid Compose project name")?;
                require(valid_name(service, b"_.-"), "invalid Compose service name")?;
                validate_docker_endpoint(endpoint)?;
                validate_root(remote_root)?;
                validate_node(node)
            }
            Self::Ssh {
                destination,
                remote_root,
                node,
            } => {
                validate_ssh(destination)?;
                validate_root(remote_root)?;
                validate_node(node)
            }
        }
    }
}

/// A command in remote coordinates. A bare program name uses the remote PATH.
pub struct RemoteCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

impl RemoteCommand {
    pub(crate) fn validate(&self) -> Result<(), InterpreterError> {
        require(valid_program(&self.program), "invalid remote program")?;
        require(
            self.cwd.is_absolute() && no_nul(self.cwd.as_os_str()),
            "invalid absolute remote path",
        )?;
        require(
            self.args.iter().all(|arg| no_nul(arg)),
            "NUL in remote argument",
        )?;
        for (name, value) in &self.env {
            let name = name.as_bytes();
            let is_identifier = name
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
                && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
            require(is_identifier, "invalid remote environment variable name")?;
            require(
                !matches!(name, b"PATH" | b"TMPDIR" | b"TMP" | b"TEMP")
                    && !name.starts_with(b"DOCKER_"),
                "reserved remote environment variable",
            )?;
            require(no_nul(value), "NUL in remote environment value")?;
        }
        Ok(())
    }
}

fn valid_name(name: &str, punctuation: &[u8]) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || punctuation.contains(&b))
}

pub(crate) fn validate_container(name: &str) -> Result<(), InterpreterError> {
    require(
        valid_name(name, b"_.-"),
        "invalid Docker container reference",
    )
}

fn validate_root(path: &Path) -> Result<(), InterpreterError> {
    require(normalize_root(path).is_ok(), "invalid absolute remote path")
}

pub(crate) fn validate_mount_path(path: &Path) -> Result<(), InterpreterError> {
    require(
        !path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|b| b"\"\r\n".contains(b)),
        "invalid Docker bind mount path",
    )
}

fn validate_node(node: &Path) -> Result<(), InterpreterError> {
    let executable = node.as_os_str();
    require(
        valid_program(executable)
            && !executable.as_bytes().contains(&b'=')
            && (node.is_absolute() || !executable.as_bytes().contains(&b'/')),
        "invalid remote Node executable",
    )
}

fn valid_program(program: &OsStr) -> bool {
    !program.is_empty() && !program.as_bytes().starts_with(b"-") && no_nul(program)
}

fn no_nul(value: &OsStr) -> bool {
    !value.as_bytes().contains(&0)
}

fn validate_docker_endpoint(endpoint: &Endpoint) -> Result<(), InterpreterError> {
    match endpoint {
        Endpoint::Unix(path) => require(
            path.is_absolute() && no_nul(path.as_os_str()),
            "invalid Docker socket path",
        ),
        Endpoint::Tcp { host, port, tls } => {
            let url = format!("tcp://{}:{port}", url_host(host));
            require(
                matches!(Endpoint::parse(&url), Ok(Endpoint::Tcp { host: parsed_host, port: parsed_port, .. })
                    if parsed_host == *host && parsed_port == *port),
                "invalid Docker TCP endpoint",
            )?;
            if let Some(tls) = tls {
                require(
                    [&tls.ca, &tls.cert, &tls.key]
                        .iter()
                        .all(|path| !path.as_os_str().is_empty() && no_nul(path.as_os_str())),
                    "invalid Docker TLS file path",
                )?;
            }
            Ok(())
        }
        Endpoint::Ssh { .. } => validate_ssh(endpoint),
        Endpoint::Context(name) => require(
            Endpoint::context(name).is_ok(),
            "invalid Docker context name",
        ),
    }
}

fn validate_ssh(endpoint: &Endpoint) -> Result<(), InterpreterError> {
    let Endpoint::Ssh { user, host, port } = endpoint else {
        return Err(InterpreterError::Invalid("expected an SSH endpoint".into()));
    };
    let user = user
        .as_ref()
        .map(|user| format!("{user}@"))
        .unwrap_or_default();
    let port = port.map(|port| format!(":{port}")).unwrap_or_default();
    let url = format!("ssh://{user}{}{port}", url_host(host));
    require(
        Endpoint::parse(&url).is_ok_and(|parsed| parsed == *endpoint),
        "invalid SSH destination",
    )
}

fn url_host(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.into()
    }
}

fn require(condition: bool, message: &str) -> Result<(), InterpreterError> {
    if condition {
        Ok(())
    } else {
        Err(InterpreterError::Invalid(message.into()))
    }
}

#[cfg(test)]
mod tests;
