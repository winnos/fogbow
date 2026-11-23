//! Unix pseudoterminal sessions.

use std::{
    io, mem,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    process::Stdio,
    ptr,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
};

use crate::{
    ExitStatus, ProcessError, Spec,
    unix::{KILL_GRACE, observe_exit, signal_group},
};

const FD_SWEEP_LIMIT: libc::rlim_t = 10240;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const INPUT_CAPACITY: usize = 16;
const OUTPUT_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

impl Size {
    fn winsize(self) -> libc::winsize {
        libc::winsize {
            ws_row: self.rows,
            ws_col: self.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Output(Vec<u8>),
    Exited(ExitStatus),
}

pub struct Session {
    events: Receiver<Event>,
    pid: u32,
    control: Arc<Mutex<Control>>,
}

struct Control {
    terminal: Option<Terminal>,
    escalation: Option<JoinHandle<()>>,
}

struct Terminal {
    _wake: OwnedFd,
    input: SyncSender<Vec<u8>>,
    master: Arc<OwnedFd>,
}

impl Session {
    /// Receive raw terminal output followed by the child's exit status.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Queue input for delivery without waiting for the child to read it.
    /// Returns WouldBlock if the queue is full, or InvalidInput above 64 KiB.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let control = self.control.lock().unwrap();
        let terminal = control.terminal.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        terminal
            .input
            .try_send(bytes.to_vec())
            .map_err(|error| match error {
                TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
                TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe.into(),
            })
    }

    /// Set the terminal window size.
    pub fn resize(&self, size: Size) -> io::Result<()> {
        let control = self.control.lock().unwrap();
        let terminal = control.terminal.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
        check(unsafe {
            libc::ioctl(
                terminal.master.as_raw_fd(),
                libc::TIOCSWINSZ as _,
                &size.winsize(),
            )
        })
    }

    /// Hang up the shell and its foreground job, then escalate in the background.
    pub fn kill(&self) {
        let mut control = self.control.lock().unwrap();
        if control.terminal.is_none() || !matches!(observe_exit(self.pid, libc::WNOHANG), Ok(false))
        {
            return;
        }
        let terminal = control.terminal.take().unwrap();
        let shell = self.pid;
        let fg = unsafe { libc::tcgetpgrp(terminal.master.as_raw_fd()) };
        let foreground = (fg > 0 && fg != shell as libc::pid_t).then_some(fg);
        signal_group(shell, libc::SIGHUP);
        if let Some(group) = foreground {
            unsafe { libc::killpg(group, libc::SIGHUP) };
        }
        // Wake both workers so they can release their ownership of the master.
        drop(terminal);
        control.escalation = Some(thread::spawn(move || {
            thread::sleep(KILL_GRACE);
            // The waiter reserves the shell's ID until this escalation finishes.
            signal_group(shell, libc::SIGKILL);
            // The foreground group belongs to a job the shell spawned, and
            // we cannot reserve its ID. Check that it is still in this session.
            if let Some(group) =
                foreground.filter(|&group| unsafe { libc::getsid(group) } == shell as libc::pid_t)
            {
                unsafe { libc::killpg(group, libc::SIGKILL) };
            }
        }));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Start a child with its own controlling terminal and shared terminal stdio.
pub fn spawn(spec: &Spec, size: Size) -> Result<Session, ProcessError> {
    let (master, slave) = open(size).map_err(ProcessError::Io)?;
    let (wake, stop) = wake_pipe().map_err(ProcessError::Io)?;
    let fd_limit = fd_sweep_limit().map_err(ProcessError::Io)?;
    let mut command = spec.command();
    command
        .stdin(Stdio::from(slave.try_clone().map_err(ProcessError::Io)?))
        .stdout(Stdio::from(slave.try_clone().map_err(ProcessError::Io)?))
        .stderr(Stdio::from(slave.try_clone().map_err(ProcessError::Io)?));
    // SAFETY: the closure uses only async-signal-safe operations before exec.
    unsafe {
        command.pre_exec(move || {
            reset_signals()?;
            check(libc::setsid())?;
            check(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0))?;
            close_inherited_fds(fd_limit);
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(ProcessError::Spawn)?;
    drop(command);
    drop(slave);

    let (input, pending) = mpsc::sync_channel(INPUT_CAPACITY);
    let (sender, events) = mpsc::sync_channel(OUTPUT_CAPACITY);
    let (status, exit) = mpsc::channel();
    let master = Arc::new(master);
    let control = Arc::new(Mutex::new(Control {
        terminal: Some(Terminal {
            _wake: wake,
            input,
            master: Arc::clone(&master),
        }),
        escalation: None,
    }));
    let stop = Arc::new(stop);
    let read_master = Arc::clone(&master);
    let read_stop = Arc::clone(&stop);
    thread::spawn(move || {
        let final_output = read_output(&read_master, &read_stop, &sender);
        drop(read_master);
        for event in final_output {
            if sender.send(event).is_err() {
                return;
            }
        }
        if let Ok(status) = exit.recv() {
            let _ = sender.send(Event::Exited(status));
        }
    });
    thread::spawn(move || write_input(&master, &stop, pending));
    let waiter = Arc::clone(&control);
    let pid = child.id();
    thread::spawn(move || {
        // Observe exit without releasing the group ID while teardown can signal it.
        let _ = observe_exit(pid, 0);
        let escalation = {
            let mut control = waiter.lock().unwrap();
            control.terminal.take();
            control.escalation.take()
        };
        if let Some(escalation) = escalation {
            let _ = escalation.join();
        }
        if let Ok(result) = child.wait() {
            let exit = match result.code() {
                Some(code) => ExitStatus::Code(code),
                None => ExitStatus::Signal(result.signal().expect("Unix signal status")),
            };
            let _ = status.send(exit);
        }
    });
    Ok(Session {
        events,
        pid,
        control,
    })
}

fn open(size: Size) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = size.winsize();
    // SAFETY: openpty initializes both descriptors on success.
    unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut size,
        ))?;
        let master = OwnedFd::from_raw_fd(master);
        let slave = OwnedFd::from_raw_fd(slave);
        cloexec(&master)?;
        cloexec(&slave)?;
        let flags = libc::fcntl(master.as_raw_fd(), libc::F_GETFL);
        check(flags)?;
        check(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFL,
            flags | libc::O_NONBLOCK,
        ))?;
        Ok((master, slave))
    }
}

fn wake_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: pipe initializes both descriptors on success.
    unsafe {
        check(libc::pipe(fds.as_mut_ptr()))?;
        let reader = OwnedFd::from_raw_fd(fds[0]);
        let writer = OwnedFd::from_raw_fd(fds[1]);
        cloexec(&reader)?;
        cloexec(&writer)?;
        Ok((writer, reader))
    }
}

fn cloexec(fd: &OwnedFd) -> io::Result<()> {
    check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })
}

fn fd_sweep_limit() -> io::Result<RawFd> {
    let mut limit = mem::MaybeUninit::<libc::rlimit>::uninit();
    unsafe {
        check(libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()))?;
        Ok(limit.assume_init().rlim_cur.min(FD_SWEEP_LIMIT) as RawFd)
    }
}

fn reset_signals() -> io::Result<()> {
    unsafe {
        let mut action: libc::sigaction = mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        check(libc::sigemptyset(&mut action.sa_mask))?;
        // The fork path in Command inherits the spawning thread's signal mask.
        check(libc::sigprocmask(
            libc::SIG_SETMASK,
            &action.sa_mask,
            ptr::null_mut(),
        ))?;
        for signal in [
            libc::SIGCHLD,
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTERM,
            libc::SIGALRM,
        ] {
            check(libc::sigaction(signal, &action, ptr::null_mut()))?;
        }
        Ok(())
    }
}

fn close_inherited_fds(limit: RawFd) {
    for fd in 3..limit {
        // Leave CLOEXEC descriptors, including Command's exec-error pipe, for exec.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            unsafe { libc::close(fd) };
        }
    }
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// Closing the write end wakes both I/O threads, even if neither consumes data.
fn poll_master(master: RawFd, stop: RawFd, interest: libc::c_short) -> io::Result<bool> {
    let mut fds = [
        libc::pollfd {
            fd: master,
            events: interest,
            revents: 0,
        },
        libc::pollfd {
            fd: stop,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        match check(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) }) {
            Ok(()) => return Ok(fds[1].revents == 0),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn read_output(master: &OwnedFd, stop: &OwnedFd, sender: &SyncSender<Event>) -> Vec<Event> {
    let master = master.as_raw_fd();
    let stop = stop.as_raw_fd();
    let mut bytes = [0; 8192];
    let mut final_output = Vec::new();
    while matches!(poll_master(master, stop, libc::POLLIN), Ok(true)) {
        match read_chunk(master, &mut bytes) {
            Ok(Some(event)) => match send_output(sender, stop, event) {
                Ok(()) => {}
                Err(TrySendError::Full(event)) => {
                    final_output.push(event);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => return final_output,
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            _ => return final_output,
        }
    }
    // Finish a bounded drain and release the master before waiting on a
    // stalled consumer. The queued data still precedes the exit event.
    for _ in 0..128 {
        match read_chunk(master, &mut bytes) {
            Ok(Some(event)) => final_output.push(event),
            _ => break,
        }
    }
    final_output
}

fn send_output(
    sender: &SyncSender<Event>,
    stop: RawFd,
    mut event: Event,
) -> Result<(), TrySendError<Event>> {
    let mut wake = libc::pollfd {
        fd: stop,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        match sender.try_send(event) {
            Err(TrySendError::Full(pending)) => event = pending,
            result => return result,
        }
        // The channel has no selectable descriptor. Retry on a short timeout,
        // or wake immediately on teardown even if the queue is still full.
        match unsafe { libc::poll(&mut wake, 1, 5) } {
            0 => {}
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            _ => return Err(TrySendError::Full(event)),
        }
    }
}

fn read_chunk(master: RawFd, bytes: &mut [u8]) -> io::Result<Option<Event>> {
    loop {
        let count = unsafe { libc::read(master, bytes.as_mut_ptr().cast(), bytes.len()) };
        match count {
            0 => return Ok(None),
            1.. => return Ok(Some(Event::Output(bytes[..count as usize].to_vec()))),
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return if is_eof(&error) { Ok(None) } else { Err(error) };
            }
        }
    }
}

fn is_eof(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::EIO)
}

fn write_input(master: &OwnedFd, stop: &OwnedFd, pending: Receiver<Vec<u8>>) {
    let master = master.as_raw_fd();
    let stop = stop.as_raw_fd();
    for bytes in pending {
        let mut remaining = bytes.as_slice();
        while !remaining.is_empty() {
            if !matches!(poll_master(master, stop, libc::POLLOUT), Ok(true)) {
                return;
            }
            let count = unsafe { libc::write(master, remaining.as_ptr().cast(), remaining.len()) };
            match count {
                1.. => remaining = &remaining[count as usize..],
                0 => return,
                _ => match io::Error::last_os_error().kind() {
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => continue,
                    _ => return,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn classifies_eio_as_eof() {
        assert!(is_eof(&io::Error::from_raw_os_error(libc::EIO)));
        assert!(!is_eof(&io::Error::from(io::ErrorKind::WouldBlock)));
    }

    #[test]
    fn both_pty_ends_are_close_on_exec() {
        let (master, slave) = open(Size { rows: 24, cols: 80 }).unwrap();
        for fd in [master, slave] {
            assert_eq!(
                unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) },
                libc::FD_CLOEXEC
            );
        }
    }

    #[test]
    fn kill_releases_the_master_during_the_grace() {
        let dir = tempfile::tempdir().unwrap();
        let session = spawn(
            &Spec {
                program: "/bin/sh".into(),
                args: ["-c", "trap '' HUP; printf x; exec /bin/sleep 30"]
                    .map(Into::into)
                    .into(),
                cwd: dir.path().to_owned(),
                env: vec![],
                env_remove: vec!["ENV".into()],
            },
            Size { rows: 24, cols: 80 },
        )
        .unwrap();
        let master = {
            let control = session.control.lock().unwrap();
            Arc::downgrade(&control.terminal.as_ref().unwrap().master)
        };
        assert!(matches!(
            session.events().recv_timeout(Duration::from_secs(5)),
            Ok(Event::Output(bytes)) if bytes == b"x"
        ));
        session.kill();
        let deadline = Instant::now() + Duration::from_secs(1);
        while master.strong_count() != 0 {
            assert!(Instant::now() < deadline, "the PTY master stayed open");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(
            session.events().recv_timeout(Duration::from_secs(5)),
            Ok(Event::Exited(ExitStatus::Signal(libc::SIGKILL)))
        ));
    }
}
