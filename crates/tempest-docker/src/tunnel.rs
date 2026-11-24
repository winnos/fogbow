use std::ffi::{OsStr, OsString};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tempest_process::{ChildPid, PipedChild, SpawnStdin, spawn_clean};
use tokio::io::{AsyncReadExt, Join};
use tokio::net::unix::pipe::{Receiver, Sender};
use tokio::task::JoinHandle;

use crate::cli::{CliEnv, connection_flags};
use crate::{DockerError, Endpoint};

const STDERR_LIMIT: usize = 64 * 1024;

pub(crate) struct Tunnel {
    group: Option<ChildPid>,
    read_stderr: Option<JoinHandle<()>>,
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
    ) -> Result<(Join<Receiver, Sender>, Self), DockerError> {
        let mut args = connection_flags(endpoint)?;
        args.extend(["system", "dial-stdio"].map(OsString::from));
        let spec = cli.make_spec(OsStr::new("docker"), args)?;
        cli.check_trust(&spec.cwd)?;
        let PipedChild {
            pid,
            stdin,
            stdout,
            stderr,
        } = spawn_clean(&spec, SpawnStdin::Piped).map_err(DockerError::Connect)?;
        // Own the group before registering the pipes, so registration errors reap it too.
        let mut tunnel = Self {
            group: Some(pid),
            read_stderr: None,
            stderr: Arc::new(Mutex::new(Vec::new())),
        };
        let stdout = Receiver::from_owned_fd(stdout).map_err(DockerError::Connect)?;
        let stdin = Sender::from_owned_fd(stdin.expect("piped tunnel stdin"))
            .map_err(DockerError::Connect)?;
        let mut pipe = Receiver::from_owned_fd(stderr).map_err(DockerError::Connect)?;
        let output = Arc::clone(&tunnel.stderr);
        tunnel.read_stderr = Some(tokio::spawn(async move {
            let mut bytes = [0; 4096];
            while let Ok(count) = pipe.read(&mut bytes).await {
                if count == 0 {
                    break;
                }
                let mut stderr = output.lock().unwrap();
                let remaining = STDERR_LIMIT - stderr.len();
                stderr.extend_from_slice(&bytes[..count.min(remaining)]);
            }
        }));
        Ok((tokio::io::join(stdout, stdin), tunnel))
    }

    pub(crate) async fn close(mut self) -> TunnelExit {
        let code = if let Some(pid) = self.kill_group() {
            // Once submitted, the reaper owns the PID even if close is cancelled.
            tokio::task::spawn_blocking(move || pid.wait())
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|status| status.code())
        } else {
            None
        };
        // A child that detaches from the process group can keep the pipe open.
        if let Some(read_stderr) = &mut self.read_stderr
            && tokio::time::timeout(Duration::from_millis(250), &mut *read_stderr)
                .await
                .is_err()
        {
            read_stderr.abort();
        }
        let output = self.stderr.lock().unwrap();
        let stderr = String::from_utf8_lossy(&output).into_owned();
        TunnelExit { code, stderr }
    }

    fn kill_group(&mut self) -> Option<ChildPid> {
        let pid = self.group.take()?;
        // The unreaped child started a process group with its PID as the group ID.
        unsafe { libc::kill(-(pid.id() as libc::pid_t), libc::SIGKILL) };
        Some(pid)
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(pid) = self.kill_group() {
            thread::spawn(move || {
                let _ = pid.wait();
            });
        }
        if let Some(read_stderr) = &self.read_stderr {
            read_stderr.abort();
        }
    }
}
