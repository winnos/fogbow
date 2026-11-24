use std::{ffi::OsStr, fmt, io, path::Path, time::SystemTime};

use tempest_process::{ProcessError, Running, Spec, spawn};
use tempest_project::TrustStore;
use tempest_run::{RunError, RunRequest, run_script};

use crate::{EntryKind, History, Suggestion, Target};

pub struct ExecuteRequest<'a> {
    pub project_root: &'a Path,
    pub suggestion: &'a Suggestion,
    pub path_env: &'a OsStr,
    /// Pass `None` to skip recording this run.
    pub history: Option<&'a History>,
}

pub struct Started {
    pub running: Running,
    /// Recording happens after spawn. A history error leaves the run active.
    pub history: io::Result<()>,
}

#[derive(Debug)]
pub enum ExecuteError {
    Untrusted,
    OutsideProject,
    HistoryRootMismatch,
    Script(RunError),
    Process(ProcessError),
}

impl fmt::Display for ExecuteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::OutsideProject => f.write_str("Working directory is outside the project"),
            Self::HistoryRootMismatch => f.write_str("History belongs to another project"),
            Self::Script(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ExecuteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Script(error) => Some(error),
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}

pub fn execute(request: &ExecuteRequest<'_>, trust: &TrustStore) -> Result<Started, ExecuteError> {
    let project_root = if let Some(history) = request.history {
        let root = request
            .project_root
            .canonicalize()
            .map_err(|_| ExecuteError::Untrusted)?;
        if history.root != root {
            return Err(ExecuteError::HistoryRootMismatch);
        }
        history.root.as_path()
    } else {
        request.project_root
    };
    let (running, package_dir) = match &request.suggestion.target {
        Target::Script {
            package_dir,
            script,
        } => {
            let canonical_dir = package_dir.canonicalize();
            let running = run_script(
                &RunRequest {
                    project_root,
                    package_dir: canonical_dir.as_deref().unwrap_or(package_dir),
                    script,
                    path_env: request.path_env,
                },
                trust,
            )
            .map_err(|error| match error {
                RunError::Untrusted => ExecuteError::Untrusted,
                other => ExecuteError::Script(other),
            })?;
            (running, Some(canonical_dir))
        }
        Target::Command { line, cwd } => (
            run_command(project_root, request.path_env, trust, line, cwd)?,
            None,
        ),
    };
    let history = request
        .history
        .filter(|_| !request.suggestion.skip_history)
        .map_or(Ok(()), |history| {
            let directory = package_dir
                .filter(|_| request.suggestion.kind == EntryKind::Script)
                .transpose()?;
            let package_dir = directory
                .as_deref()
                .map(|directory| directory.strip_prefix(&history.root))
                .transpose()
                .map_err(io::Error::other)?;
            history.record_with_package(
                &request.suggestion.display,
                request.suggestion.kind,
                package_dir,
                SystemTime::now(),
            )
        });
    Ok(Started { running, history })
}

fn run_command(
    project_root: &Path,
    path_env: &OsStr,
    trust: &TrustStore,
    line: &str,
    cwd: &Path,
) -> Result<Running, ExecuteError> {
    let root = project_root
        .canonicalize()
        .map_err(|_| ExecuteError::Untrusted)?;
    require_trust(trust, &root)?;
    let cwd = cwd
        .canonicalize()
        .map_err(|_| ExecuteError::OutsideProject)?;
    if !cwd.starts_with(&root) || !cwd.is_dir() {
        return Err(ExecuteError::OutsideProject);
    }
    let spec = Spec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), line.into()],
        cwd,
        env: vec![("PATH".into(), path_env.to_owned())],
        env_remove: Vec::new(),
    };
    require_trust(trust, &root)?;
    spawn(&spec).map_err(ExecuteError::Process)
}

fn require_trust(trust: &TrustStore, root: &Path) -> Result<(), ExecuteError> {
    if TrustStore::load(trust.directory()).is_trusted(root) {
        Ok(())
    } else {
        Err(ExecuteError::Untrusted)
    }
}
