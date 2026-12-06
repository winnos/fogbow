use std::{
    ffi::{OsStr, OsString},
    fmt, io,
    path::Path,
    time::SystemTime,
};

use tempest_process::{ProcessError, Running, Spec, spawn};
use tempest_project::TrustStore;
use tempest_run::{RunError, RunRequest, run_script_with_env};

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
    NotRunnable,
    Untrusted,
    OutsideProject,
    HistoryRootMismatch,
    Script(RunError),
    Process(ProcessError),
    PythonConfiguration,
}

impl fmt::Display for ExecuteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunnable => {
                f.write_str("JavaScript Debug configurations start a debug session")
            }
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::OutsideProject => f.write_str("Working directory is outside the project"),
            Self::HistoryRootMismatch => f.write_str("History belongs to another project"),
            Self::Script(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
            Self::PythonConfiguration => {
                f.write_str("Start Python configurations from the project Run selector")
            }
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
    execute_with_env(request, &[], trust)
}

/// Execute a suggestion with additional environment variables. The request's PATH takes precedence.
pub fn execute_with_env(
    request: &ExecuteRequest<'_>,
    extra_env: &[(OsString, OsString)],
    trust: &TrustStore,
) -> Result<Started, ExecuteError> {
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
            let running = run_script_with_env(
                &RunRequest {
                    project_root,
                    package_dir: canonical_dir.as_deref().unwrap_or(package_dir),
                    script,
                    path_env: request.path_env,
                },
                extra_env,
                trust,
            )
            .map_err(|error| match error {
                RunError::Untrusted => ExecuteError::Untrusted,
                other => ExecuteError::Script(other),
            })?;
            (running, Some(canonical_dir))
        }
        Target::Command { line, cwd } => (
            run_command(
                project_root,
                request.path_env,
                extra_env,
                trust,
                line,
                cwd,
                #[cfg(test)]
                || {},
            )?,
            None,
        ),
        Target::JavaScriptDebug(_) => return Err(ExecuteError::NotRunnable),
        Target::Python(_) => return Err(ExecuteError::PythonConfiguration),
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
    extra_env: &[(OsString, OsString)],
    trust: &TrustStore,
    line: &str,
    cwd: &Path,
    #[cfg(test)] before_spawn: impl FnOnce(),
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
    let mut env = extra_env.to_vec();
    env.push(("PATH".into(), path_env.to_owned()));
    let spec = Spec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), line.into()],
        cwd,
        env,
        env_remove: Vec::new(),
    };
    #[cfg(test)]
    before_spawn();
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

#[cfg(test)]
mod tests {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };

    use tempest_process::{Event, ExitStatus};

    use super::*;

    #[test]
    fn refuses_shell_spawn_when_trust_is_revoked_after_preparation() {
        let root = tempfile::tempdir().unwrap();
        let support = root.path().join("support");
        let mut trust = TrustStore::load(&support);
        trust.trust(root.path()).unwrap();
        let mut revoked = false;
        let result = run_command(
            root.path(),
            OsStr::new(""),
            &[],
            &trust,
            "printf '%s' \"$$\"",
            root.path(),
            || {
                fs::write(support.join("trust.json"), "[]").unwrap();
                revoked = true;
            },
        );
        assert!(
            revoked,
            "shell preparation never reached the second trust check"
        );
        if let Ok(running) = result {
            // Reap the unexpected shell before reporting a failed trust check.
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stdout = Vec::new();
            loop {
                match running
                    .events()
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap()
                {
                    Event::Stdout(bytes) => stdout.extend(bytes),
                    Event::Exited(status) => {
                        assert_eq!(status, ExitStatus::Code(0));
                        break;
                    }
                    Event::Stderr(bytes) => panic!("unexpected shell stderr: {bytes:?}"),
                }
            }
            let pid: libc::pid_t = std::str::from_utf8(&stdout).unwrap().parse().unwrap();
            for pid in [pid, -pid] {
                while !((unsafe { libc::kill(pid, 0) } == -1)
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
                {
                    assert!(Instant::now() < deadline, "unexpected shell {pid} survived");
                    thread::sleep(Duration::from_millis(5));
                }
            }
            panic!("shell spawned after trust was revoked");
        }
        assert!(matches!(result, Err(ExecuteError::Untrusted)));
    }
}
