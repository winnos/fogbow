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
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use crate::{ExitStatus, ProcessError, Spec};

const FD_SWEEP_LIMIT: libc::rlim_t = 10240;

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
    terminal: Arc<Mutex<Option<Terminal>>>,
}

struct Terminal {
    _wake: OwnedFd,
    input: Sender<Vec<u8>>,
}

impl Session {
    /// Receive raw terminal output followed by the child's exit status.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Queue input for delivery without waiting for the child to read it.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let terminal = self.terminal.lock().unwrap();
        terminal
            .as_ref()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .input
            .send(bytes.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.terminal.lock().unwrap().take();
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

    let (input, pending) = mpsc::channel();
    let (sender, events) = mpsc::channel();
    let (status, exit) = mpsc::channel();
    let terminal = Arc::new(Mutex::new(Some(Terminal { _wake: wake, input })));
    let master = Arc::new(master);
    let stop = Arc::new(stop);
    let read_master = Arc::clone(&master);
    let read_stop = Arc::clone(&stop);
    thread::spawn(move || {
        read_output(&read_master, &read_stop, &sender);
        drop(read_master);
        if let Ok(status) = exit.recv() {
            let _ = sender.send(Event::Exited(status));
        }
    });
    thread::spawn(move || write_input(&master, &stop, pending));
    let control = Arc::clone(&terminal);
    thread::spawn(move || {
        let result = child.wait();
        control.lock().unwrap().take();
        if let Ok(result) = result {
            let exit = match result.code() {
                Some(code) => ExitStatus::Code(code),
                None => ExitStatus::Signal(result.signal().expect("Unix signal status")),
            };
            let _ = status.send(exit);
        }
    });
    Ok(Session { events, terminal })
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

fn read_output(master: &OwnedFd, stop: &OwnedFd, sender: &Sender<Event>) {
    let master = master.as_raw_fd();
    let stop = stop.as_raw_fd();
    let mut bytes = [0; 8192];
    while let Ok(active) = poll_master(master, stop, libc::POLLIN) {
        if !active {
            // Limit the final drain even if a surviving background job keeps writing.
            for _ in 0..128 {
                if !send_output(master, &mut bytes, sender).unwrap_or(false) {
                    break;
                }
            }
            break;
        }
        match send_output(master, &mut bytes, sender) {
            Ok(true) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            _ => break,
        }
    }
}

fn send_output(master: RawFd, bytes: &mut [u8], sender: &Sender<Event>) -> io::Result<bool> {
    loop {
        let count = unsafe { libc::read(master, bytes.as_mut_ptr().cast(), bytes.len()) };
        match count {
            0 => return Ok(false),
            1.. => {
                return Ok(sender
                    .send(Event::Output(bytes[..count as usize].to_vec()))
                    .is_ok());
            }
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return if is_eof(&error) {
                    Ok(false)
                } else {
                    Err(error)
                };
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
}
