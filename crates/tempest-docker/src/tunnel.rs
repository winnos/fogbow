use std::ffi::{OsStr, OsString};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, Join};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use crate::cli::{CliEnv, connection_flags};
use crate::{DockerError, Endpoint};

const STDERR_LIMIT: usize = 64 * 1024;

pub(crate) struct Tunnel {
    child: Child,
    group: Option<libc::pid_t>,
    read_stderr: JoinHandle<()>,
    stderr: Arc<Mutex<Vec<u8>>>,
}

pub(crate) struct TunnelExit {
    code: Option<i32>,
    stderr: String,
}

impl TunnelExit {
    pub(crate) fn report(self, error: DockerError) -> DockerError {
        match error {
            DockerError::Connect(_) => DockerError::Cli {
                code: self.code,
                stderr: self.stderr,
            },
            DockerError::Timeout => DockerError::TunnelTimeout {
                stderr: self.stderr,
            },
            error => error,
        }
    }
}

impl Tunnel {
    pub(crate) fn spawn(
        endpoint: &Endpoint,
        cli: &CliEnv,
    ) -> Result<(Join<ChildStdout, ChildStdin>, Self), DockerError> {
        let mut args = connection_flags(endpoint)?;
        args.extend(["system", "dial-stdio"].map(OsString::from));
        let spec = cli.make_spec(OsStr::new("docker"), args)?;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(key, value)| (key, value)));
        for key in &spec.env_remove {
            command.env_remove(key);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        cli.check_trust(&spec.cwd)?;
        let close_fds =
            tempest_process::close_inherited_fds_on_exec().map_err(DockerError::Connect)?;
        // SAFETY: the hook only calls async-signal-safe functions before exec.
        unsafe { command.pre_exec(close_fds) };
        let mut child = command.spawn().map_err(DockerError::Connect)?;
        let group = child.id().map(|pid| pid as libc::pid_t);
        let stdout = child.stdout.take().expect("piped tunnel stdout");
        let stdin = child.stdin.take().expect("piped tunnel stdin");
        let mut pipe = child.stderr.take().expect("piped tunnel stderr");
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&stderr);
        let read_stderr = tokio::spawn(async move {
            let mut bytes = [0; 4096];
            while let Ok(count) = pipe.read(&mut bytes).await {
                if count == 0 {
                    break;
                }
                let mut stderr = output.lock().unwrap();
                let remaining = STDERR_LIMIT - stderr.len();
                stderr.extend_from_slice(&bytes[..count.min(remaining)]);
            }
        });
        Ok((
            tokio::io::join(stdout, stdin),
            Self {
                child,
                group,
                read_stderr,
                stderr,
            },
        ))
    }

    pub(crate) async fn close(mut self) -> TunnelExit {
        self.kill_group();
        let code = self
            .child
            .wait()
            .await
            .ok()
            .and_then(|status| status.code());
        // A child that detaches from the process group can keep the pipe open.
        if tokio::time::timeout(Duration::from_millis(250), &mut self.read_stderr)
            .await
            .is_err()
        {
            self.read_stderr.abort();
        }
        let output = self.stderr.lock().unwrap();
        let stderr = String::from_utf8_lossy(&output).into_owned();
        TunnelExit { code, stderr }
    }

    fn kill_group(&mut self) {
        if let Some(pid) = self.group.take() {
            // The unreaped child started a process group with its PID as the group ID.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.kill_group();
        self.read_stderr.abort();
    }
}
