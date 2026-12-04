use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use crate::{Endpoint, InterpreterError, path_map::normalize_root};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interpreter {
    Local,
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

fn validate_root(path: &Path) -> Result<(), InterpreterError> {
    require(normalize_root(path).is_ok(), "invalid absolute remote path")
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

fn validate_ssh(endpoint: &Endpoint) -> Result<(), InterpreterError> {
    let Endpoint { user, host, port } = endpoint;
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
