//! A trusted agent subprocess with asynchronous pipes and group shutdown.

use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fmt, io,
    os::fd::AsRawFd,
    path::Path,
    pin::pin,
    process::ExitStatus,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures::future::{Either, select};
use tempest_process::{ChildPid, PipedChild, SpawnStdin, Spec, spawn_clean};
use tokio::{
    io::AsyncReadExt,
    net::unix::pipe::{Receiver, Sender},
    signal::unix::{Signal, SignalKind, signal},
    sync::oneshot,
    task::JoinHandle,
    time::timeout,
};

use crate::discovery::trusted_root;

const STDIN_GRACE: Duration = Duration::from_millis(500);
const TERM_GRACE: Duration = Duration::from_secs(2);
pub const STDERR_TAIL_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum SpawnError {
    Untrusted,
    Io(io::Error),
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Agent Chat is disabled in untrusted folders."),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SpawnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Untrusted => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl From<io::Error> for SpawnError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub struct AgentProcess {
    leader: ProcessGroup,
    child_signal: Signal,
    status: Option<ExitStatus>,
    /// A protocol that takes ownership of stdin must close it before shutdown.
    pub stdin: Option<Sender>,
    pub stdout: Option<Receiver>,
    stderr: Stderr,
}

impl AgentProcess {
    /// Recheck persisted trust and launch in the canonical project directory.
    /// Call from a Tokio runtime with I/O and time enabled.
    pub fn spawn(
        root: &Path,
        trust_directory: &Path,
        executable: &Path,
        args: Vec<OsString>,
        path: &OsStr,
    ) -> Result<Self, SpawnError> {
        let root = trusted_root(root, trust_directory).ok_or(SpawnError::Untrusted)?;
        let spec = Spec {
            program: root.join(executable),
            args,
            cwd: root,
            env: vec![("PATH".into(), path.to_owned())],
            env_remove: Vec::new(),
        };
        let child_signal = signal(SignalKind::child())?;
        let PipedChild {
            pid,
            stdin,
            stdout,
            stderr,
        } = spawn_clean(&spec, SpawnStdin::Piped)?;
        let leader = ProcessGroup(Some(pid));
        let stdin = Sender::from_owned_fd(stdin.expect("piped agent stdin"))?;
        let stdout = Receiver::from_owned_fd(stdout)?;
        let stderr = Stderr::new(Receiver::from_owned_fd(stderr)?);
        Ok(Self {
            leader,
            child_signal,
            status: None,
            stdin: Some(stdin),
            stdout: Some(stdout),
            stderr,
        })
    }

    pub fn id(&self) -> Option<u32> {
        self.leader.0.as_ref().map(ChildPid::id)
    }

    /// Snapshot for a live error message. The bytes may contain private data.
    pub fn stderr_tail(&self) -> Vec<u8> {
        self.stderr.tail.lock().unwrap().iter().copied().collect()
    }

    /// Wait for a natural exit, clean up remaining group members, and reap.
    /// This can be cancelled while waiting on the leader.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = if let Some(status) = self.status {
            status
        } else {
            self.observe_exit().await?;
            let leader = self.leader.0.take().expect("unreaped agent");
            // The unreaped leader keeps the process group ID reserved.
            leader.kill_group();
            let status = leader.wait()?;
            self.status = Some(status);
            status
        };
        self.stderr.finish().await;
        Ok(status)
    }

    /// Close a session, allowing the agent to exit on stdin EOF first.
    pub async fn shutdown(&mut self) -> io::Result<ExitStatus> {
        self.shutdown_with_grace(true).await
    }

    /// Quit or switch projects without waiting for an EOF-driven exit.
    pub async fn shutdown_now(&mut self) -> io::Result<ExitStatus> {
        self.shutdown_with_grace(false).await
    }

    pub(crate) async fn kill_now(&mut self) -> io::Result<ExitStatus> {
        self.stdin.take();
        if let Some(leader) = &self.leader.0 {
            leader.kill_group();
        }
        self.wait().await
    }

    async fn shutdown_with_grace(&mut self, stdin_grace: bool) -> io::Result<ExitStatus> {
        self.stdin.take();
        if self.status.is_none() && (!stdin_grace || !self.exits_within(STDIN_GRACE).await?) {
            let leader = self.leader.0.as_ref().expect("unreaped agent");
            unsafe { libc::killpg(leader.id() as libc::pid_t, libc::SIGTERM) };
            if !self.exits_within(TERM_GRACE).await? {
                self.leader.0.as_ref().expect("unreaped agent").kill_group();
            }
        }
        self.wait().await
    }

    async fn exits_within(&mut self, grace: Duration) -> io::Result<bool> {
        match timeout(grace, self.observe_exit()).await {
            Ok(result) => result.map(|()| true),
            Err(_) => Ok(false),
        }
    }

    async fn observe_exit(&mut self) -> io::Result<()> {
        if let Some(leader) = &self.leader.0 {
            while !leader.has_exited()? {
                self.child_signal
                    .recv()
                    .await
                    .ok_or_else(|| io::Error::other("Agent exit listener closed"))?;
            }
        }
        Ok(())
    }
}

struct ProcessGroup(Option<ChildPid>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(leader) = &self.0 {
            leader.kill_group();
        }
    }
}

struct Stderr {
    tail: Arc<Mutex<VecDeque<u8>>>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Stderr {
    fn new(pipe: Receiver) -> Self {
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_BYTES)));
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(drain_stderr(pipe, tail.clone(), stopped));
        Self {
            tail,
            stop: Some(stop),
            task,
        }
    }

    async fn finish(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if !self.task.is_finished() {
            let _ = (&mut self.task).await;
        }
    }
}

impl Drop for Stderr {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn drain_stderr(
    mut pipe: Receiver,
    tail: Arc<Mutex<VecDeque<u8>>>,
    mut stop: oneshot::Receiver<()>,
) {
    let mut buffer = [0; 8192];
    let append = |bytes: &[u8]| {
        let mut tail = tail.lock().unwrap();
        let overflow = (tail.len() + bytes.len()).saturating_sub(STDERR_TAIL_BYTES);
        tail.drain(..overflow);
        tail.extend(bytes);
    };
    loop {
        match select(&mut stop, pin!(pipe.read(&mut buffer))).await {
            Either::Left(_) => break,
            Either::Right((Ok(count), _)) if count > 0 => append(&buffer[..count]),
            Either::Right(_) => return,
        }
    }

    // Capture bytes already written without waiting for an out-of-group
    // process that may still hold a copy of the pipe.
    let mut queued: libc::c_int = 0;
    if unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &mut queued) } == -1 {
        return;
    }
    let mut remaining = queued as usize;
    while remaining > 0 {
        let limit = buffer.len().min(remaining);
        let Ok(count @ 1..) = pipe.read(&mut buffer[..limit]).await else {
            break;
        };
        append(&buffer[..count]);
        remaining -= count;
    }
}
