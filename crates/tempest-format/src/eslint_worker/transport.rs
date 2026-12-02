use std::{
    fs::File,
    io::{self, Read, Write},
    marker::PhantomData,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::ExitStatus,
    time::{Duration, Instant},
};

use tempest_process::{ChildPid, SpawnStdin, Spec, spawn_clean};

use super::WireReply;

const CHUNK: usize = 8192;
const MAX_LINE: usize = 64 * 1024 * 1024;
const SHUTDOWN_GRACE: Duration = Duration::from_millis(250);

pub(crate) trait Reply: serde::de::DeserializeOwned {
    const TOOL: &str;

    fn id(&self) -> u64;
}

pub(crate) struct Transport<R: Reply = WireReply> {
    child: Option<ChildPid>,
    exit_watch: Option<OwnedFd>,
    stdin: Option<File>,
    stdout: Option<File>,
    stderr: Option<File>,
    line: Vec<u8>,
    stderr_tail: Vec<u8>,
    reply: PhantomData<R>,
}

impl<R: Reply> Transport<R> {
    pub(crate) fn spawn(spec: &Spec) -> io::Result<Self> {
        let child = spawn_clean(spec, SpawnStdin::Piped)?;
        let mut transport = Self {
            child: Some(child.pid),
            exit_watch: None,
            stdin: child.stdin.map(File::from),
            stdout: Some(File::from(child.stdout)),
            stderr: Some(File::from(child.stderr)),
            line: Vec::new(),
            stderr_tail: Vec::new(),
            reply: PhantomData,
        };
        for pipe in [&transport.stdin, &transport.stdout, &transport.stderr]
            .into_iter()
            .flatten()
        {
            nonblocking(pipe)?;
        }
        transport.exit_watch = watch_exit(transport.child.as_ref().expect("unreaped worker"))?;
        Ok(transport)
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.as_ref().expect("unreaped worker").id()
    }

    pub(crate) fn exited(&self) -> io::Result<bool> {
        self.child.as_ref().expect("unreaped worker").has_exited()
    }

    pub(crate) fn poll(
        &mut self,
        wake: &mut UnixStream,
        send: &mut &[u8],
        expected: Option<u64>,
        wait: Option<Duration>,
    ) -> io::Result<Option<R>> {
        if self.exit_watch.is_none() && self.exited()? {
            return Ok(None);
        }
        let stdin = self.stdin.as_ref().filter(|_| !send.is_empty());
        let mut fds = [
            poll_fd(stdin, libc::POLLOUT),
            poll_fd(self.stdout.as_ref(), libc::POLLIN),
            poll_fd(self.stderr.as_ref(), libc::POLLIN),
            poll_fd(Some(wake), libc::POLLIN),
            poll_fd(self.exit_watch.as_ref(), libc::POLLIN),
        ];
        poll_ready(&mut fds, wait)?;

        let mut chunk = [0; CHUNK];
        if fds[3].revents != 0 {
            let _ = wake.read(&mut chunk);
        }
        if fds[2].revents != 0 {
            self.read_stderr(&mut chunk)?;
        }
        if fds[0].revents != 0 {
            match self.stdin.as_mut().expect("polled stdin").write(send) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(size) => *send = &send[size..],
                Err(error) => retryable(error)?,
            }
        }
        if fds[1].revents == 0 {
            return Ok(None);
        }
        match self
            .stdout
            .as_mut()
            .expect("polled stdout")
            .read(&mut chunk)
        {
            Ok(0) => {
                self.stdout = None;
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("{} closed stdout", R::TOOL),
                ))
            }
            Ok(size) => self.read_lines(&chunk[..size], expected),
            Err(error) => retryable(error).map(|_| None),
        }
    }

    fn read_lines(&mut self, chunk: &[u8], expected: Option<u64>) -> io::Result<Option<R>> {
        let mut reply = None;
        let mut unexpected = 0;
        for part in chunk.split_inclusive(|byte| *byte == b'\n') {
            if self.line.len() + part.len() > MAX_LINE {
                return Err(io::Error::other(format!(
                    "{} response exceeds the stdout limit",
                    R::TOOL
                )));
            }
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                if self.line != b"\n" {
                    match serde_json::from_slice::<R>(&self.line) {
                        Ok(message) if Some(message.id()) == expected => reply = Some(message),
                        _ => unexpected += 1,
                    }
                }
                self.line.clear();
            }
        }
        if unexpected > 0 {
            Self::log(format_args!("skipped {unexpected} unexpected stdout lines"));
        }
        Ok(reply)
    }

    fn read_stderr(&mut self, chunk: &mut [u8; CHUNK]) -> io::Result<usize> {
        let Some(stderr) = &mut self.stderr else {
            return Ok(0);
        };
        match stderr.read(chunk) {
            Ok(0) => {
                self.stderr = None;
                Ok(0)
            }
            Ok(size) => {
                let discard = (self.stderr_tail.len() + size).saturating_sub(CHUNK);
                self.stderr_tail.drain(..discard);
                self.stderr_tail.extend_from_slice(&chunk[..size]);
                Ok(size)
            }
            Err(error) => retryable(error).map(|_| 0),
        }
    }

    pub(crate) fn finish(&mut self, wake: &mut UnixStream, graceful: bool) -> Option<ExitStatus> {
        self.stdin = None;
        if graceful {
            let started = Instant::now();
            while started.elapsed() < SHUTDOWN_GRACE && matches!(self.exited(), Ok(false)) {
                let _ = self.poll(wake, &mut &[][..], None, Some(Duration::from_millis(10)));
            }
        }
        let status = self.kill_and_reap();
        let mut chunk = [0; CHUNK];
        for _ in 0..16 {
            if !matches!(self.read_stderr(&mut chunk), Ok(size) if size > 0) {
                break;
            }
        }
        if !self.stderr_tail.is_empty() {
            let tail: String = String::from_utf8_lossy(&self.stderr_tail)
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                .collect();
            if !tail.is_empty() {
                Self::log(format_args!("worker stderr tail: {tail}"));
            }
        }
        status
    }

    fn log(message: std::fmt::Arguments<'_>) {
        let _ = writeln!(
            io::stderr().lock(),
            "tempest-{}: {message}",
            R::TOOL.to_ascii_lowercase()
        );
    }

    fn kill_and_reap(&mut self) -> Option<ExitStatus> {
        let child = self.child.take()?;
        self.exit_watch = None;
        child.kill_group();
        match child.wait() {
            Ok(status) => Some(status),
            Err(error) => {
                Self::log(format_args!("could not reap worker: {error}"));
                None
            }
        }
    }
}

impl<R: Reply> Drop for Transport<R> {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

pub(crate) fn wait_for_wake(wake: &mut UnixStream) -> io::Result<()> {
    let mut fd = poll_fd(Some(wake), libc::POLLIN);
    poll_ready(std::slice::from_mut(&mut fd), None)?;
    if fd.revents != 0 {
        let _ = wake.read(&mut [0; CHUNK]);
    }
    Ok(())
}

fn poll_fd(fd: Option<&impl AsRawFd>, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: fd.map_or(-1, AsRawFd::as_raw_fd),
        events,
        revents: 0,
    }
}

fn poll_ready(fds: &mut [libc::pollfd], wait: Option<Duration>) -> io::Result<()> {
    let millis = wait.map_or(-1, |wait| {
        wait.as_millis().clamp(1, i32::MAX as u128) as i32
    });
    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) } < 0 {
        return retryable(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn watch_exit(child: &ChildPid) -> io::Result<Option<OwnedFd>> {
    use std::{os::fd::FromRawFd, ptr};

    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(io::Error::last_os_error());
    }
    let queue = unsafe { OwnedFd::from_raw_fd(queue) };
    let event = libc::kevent {
        ident: child.id() as _,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: ptr::null_mut(),
    };
    loop {
        if unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &event,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        } == 0
        {
            return Ok(Some(queue));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) && child.has_exited()? {
            return Ok(None);
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(target_os = "linux")]
fn watch_exit(child: &ChildPid) -> io::Result<Option<OwnedFd>> {
    use std::os::fd::FromRawFd;

    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as libc::pid_t, 0u32) };
    if fd >= 0 {
        return Ok(Some(unsafe { OwnedFd::from_raw_fd(fd as _) }));
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // Kernels without pidfd support can still detect closed worker pipes.
        Some(libc::ENOSYS | libc::EPERM) => Ok(None),
        _ => Err(error),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn watch_exit(_: &ChildPid) -> io::Result<Option<OwnedFd>> {
    Ok(None)
}

fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    let fd = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn retryable(error: io::Error) -> io::Result<()> {
    match error.kind() {
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => Ok(()),
        _ => Err(error),
    }
}
