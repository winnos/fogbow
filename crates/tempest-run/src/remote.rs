use std::fmt;

use tempest_interpreter::{InterpreterError, Remote, RemoteCommand, RemoteRunning};
use tempest_project::TrustStore;

use crate::{RunError, RunRequest, run::prepare_script, run_script};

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
