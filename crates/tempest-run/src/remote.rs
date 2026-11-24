use std::{ffi::OsStr, fmt, path::Path};

use tempest_interpreter::{InterpreterError, Remote, RemoteCommand, RemoteRunning};
use tempest_process::{Spec, spawn};
use tempest_project::TrustStore;

use crate::{
    RunError, RunRequest,
    run::{prepare_script, require_trust, trusted_root},
    run_script,
};

pub struct CommandRequest<'a> {
    pub project_root: &'a Path,
    pub cwd: &'a Path,
    pub line: &'a str,
    /// Used only by the local interpreter.
    pub path_env: &'a OsStr,
}

#[derive(Debug)]
pub enum RemoteRunError {
    Run(RunError),
    OutsideProject,
    Interpreter(InterpreterError),
}

impl fmt::Display for RemoteRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(error) => error.fmt(f),
            Self::OutsideProject => f.write_str("Working directory is outside the project"),
            Self::Interpreter(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RemoteRunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Run(error) => Some(error),
            Self::OutsideProject => None,
            Self::Interpreter(error) => Some(error),
        }
    }
}

impl From<RunError> for RemoteRunError {
    fn from(error: RunError) -> Self {
        Self::Run(error)
    }
}

impl From<InterpreterError> for RemoteRunError {
    fn from(error: InterpreterError) -> Self {
        Self::Interpreter(error)
    }
}

/// Run a declared package script through the selected interpreter.
pub fn run_script_on(
    request: &RunRequest<'_>,
    remote: &Remote,
    trust: &TrustStore,
) -> Result<RemoteRunning, RemoteRunError> {
    let Some(paths) = remote.paths() else {
        return Ok(run_script(request, trust)?.into());
    };
    let script = prepare_script(request, trust)?;
    let cwd = paths
        .to_remote(&script.cwd)
        .map_err(InterpreterError::Path)?;
    Ok(remote.spawn(&RemoteCommand {
        program: script.program.into(),
        args: script.args,
        cwd,
        env: Vec::new(),
    })?)
}

/// Run a shell line from a directory inside a trusted project.
pub fn run_command_on(
    request: &CommandRequest<'_>,
    remote: &Remote,
    trust: &TrustStore,
) -> Result<RemoteRunning, RemoteRunError> {
    let root = trusted_root(request.project_root, trust)?;
    let cwd = request
        .cwd
        .canonicalize()
        .map_err(|_| RemoteRunError::OutsideProject)?;
    if !cwd.starts_with(&root) || !cwd.is_dir() {
        return Err(RemoteRunError::OutsideProject);
    }
    let args = vec!["-c".into(), request.line.into()];
    if let Some(paths) = remote.paths() {
        let cwd = paths.to_remote(&cwd).map_err(InterpreterError::Path)?;
        return Ok(remote.spawn(&RemoteCommand {
            program: "/bin/sh".into(),
            args,
            cwd,
            env: Vec::new(),
        })?);
    }
    let spec = Spec {
        program: "/bin/sh".into(),
        args,
        cwd,
        env: vec![("PATH".into(), request.path_env.to_owned())],
        env_remove: Vec::new(),
    };
    require_trust(trust, &root)?;
    Ok(spawn(&spec).map_err(RunError::Process)?.into())
}
