use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    process::ExitStatus,
    time::{Duration, Instant},
};

use tempest_process::{ChildPid, SpawnStdin, Spec, spawn_clean};

use super::{WireReply, worker_log};

const CHUNK: usize = 8192;
const MAX_LINE: usize = 64 * 1024 * 1024;
const SHUTDOWN_GRACE: Duration = Duration::from_millis(250);

pub(super) struct Transport {
    child: Option<ChildPid>,
    stdin: Option<File>,
    stdout: Option<File>,
    stderr: Option<File>,
    line: Vec<u8>,
    stderr_tail: Vec<u8>,
}

impl Transport {
    pub(super) fn spawn(spec: &Spec) -> io::Result<Self> {
        let child = spawn_clean(spec, SpawnStdin::Piped)?;
        let transport = Self {
            child: Some(child.pid),
            stdin: child.stdin.map(File::from),
            stdout: Some(File::from(child.stdout)),
            stderr: Some(File::from(child.stderr)),
            line: Vec::new(),
            stderr_tail: Vec::new(),
        };
        for pipe in [&transport.stdin, &transport.stdout, &transport.stderr]
            .into_iter()
            .flatten()
        {
            nonblocking(pipe)?;
        }
        Ok(transport)
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.as_ref().expect("unreaped worker").id()
    }

    pub(super) fn exited(&self) -> io::Result<bool> {
        self.child.as_ref().expect("unreaped worker").has_exited()
    }

    pub(super) fn poll(
        &mut self,
        wake: &mut UnixStream,
        send: &mut &[u8],
        expected: Option<u64>,
        wait: Option<Duration>,
    ) -> io::Result<Option<WireReply>> {
        let fd = |pipe: Option<&File>, events| libc::pollfd {
            fd: pipe.map_or(-1, AsRawFd::as_raw_fd),
            events,
            revents: 0,
        };
        let stdin = self.stdin.as_ref().filter(|_| !send.is_empty());
        let mut fds = [
            fd(stdin, libc::POLLOUT),
            fd(self.stdout.as_ref(), libc::POLLIN),
            fd(self.stderr.as_ref(), libc::POLLIN),
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let millis = wait.map_or(-1, |wait| {
            wait.as_millis().clamp(1, i32::MAX as u128) as i32
        });
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) } < 0 {
            return retryable(io::Error::last_os_error()).map(|_| None);
        }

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
                    "ESLint closed stdout",
                ))
            }
            Ok(size) => self.read_lines(&chunk[..size], expected),
            Err(error) => retryable(error).map(|_| None),
        }
    }

    fn read_lines(&mut self, chunk: &[u8], expected: Option<u64>) -> io::Result<Option<WireReply>> {
        let mut reply = None;
        let mut unexpected = 0;
        for part in chunk.split_inclusive(|byte| *byte == b'\n') {
            if self.line.len() + part.len() > MAX_LINE {
                return Err(io::Error::other("ESLint response exceeds the stdout limit"));
            }
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                if self.line != b"\n" {
                    match serde_json::from_slice::<WireReply>(&self.line) {
                        Ok(message) if Some(message.id) == expected => reply = Some(message),
                        _ => unexpected += 1,
                    }
                }
                self.line.clear();
            }
        }
        if unexpected > 0 {
            worker_log(format_args!("skipped {unexpected} unexpected stdout lines"));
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

    pub(super) fn finish(&mut self, wake: &mut UnixStream, graceful: bool) -> Option<ExitStatus> {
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
                worker_log(format_args!("worker stderr tail: {tail}"));
            }
        }
        status
    }

    fn kill_and_reap(&mut self) -> Option<ExitStatus> {
        let child = self.child.take()?;
        child.kill_group();
        match child.wait() {
            Ok(status) => Some(status),
            Err(error) => {
                worker_log(format_args!("could not reap worker: {error}"));
                None
            }
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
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
