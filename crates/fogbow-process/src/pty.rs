//! Unix pseudoterminal sessions.

use std::{
    io::{self, Write},
    mem,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    ptr,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
};

#[cfg(not(target_os = "macos"))]
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use crate::{
    ExitStatus, ProcessError, Spec,
    unix::{KILL_GRACE, fd_limit, observe_exit, signal_group},
};

#[cfg(not(target_os = "macos"))]
use crate::unix::close_inherited_fds;
#[cfg(target_os = "macos")]
mod apple;
#[cfg(target_os = "macos")]
use apple::{GuardExit, Trigger as Wake, start as start_child, wake_channel};
#[cfg(not(target_os = "macos"))]
use wake_pipe as wake_channel;
#[cfg(not(target_os = "macos"))]
type Wake = OwnedFd;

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
    handle: Handle,
}

/// Share input and process control with other threads while the session owns
/// the event receiver and teardown.
#[derive(Clone)]
pub struct Handle {
    pid: u32,
    control: Arc<Mutex<Control>>,
}

struct Control {
    terminal: Option<Terminal>,
    escalation: Option<JoinHandle<()>>,
}

struct Terminal {
    _wake: Wake,
    input: SyncSender<Vec<u8>>,
    master: Arc<OwnedFd>,
    foreground: UnixStream,
    #[cfg(target_os = "macos")]
    guard: libc::pid_t,
    #[cfg(target_os = "macos")]
    guard_queue: OwnedFd,
}

impl Session {
    /// Receive raw terminal output followed by the child's exit status.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Share control of the session without transferring ownership.
    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Queue input for delivery without waiting for the child to read it.
    /// Returns WouldBlock if the queue is full, or InvalidInput above 64 KiB.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.handle.write(bytes)
    }

    /// Set the terminal window size.
    pub fn resize(&self, size: Size) -> io::Result<()> {
        self.handle.resize(size)
    }

    /// Hang up the shell and its foreground job, then escalate in the background.
    pub fn kill(&self) {
        self.handle.kill();
    }
}

impl Handle {
    /// Return the PTY child's process group. The child is the session leader.
    pub fn child_group(&self) -> libc::pid_t {
        self.pid as libc::pid_t
    }

    /// Read the PTY's foreground process group while the terminal is open.
    pub fn foreground_group(&self) -> Option<libc::pid_t> {
        let control = self.control.lock().unwrap();
        let terminal = control.terminal.as_ref()?;
        let group = unsafe { libc::tcgetpgrp(terminal.master.as_raw_fd()) };
        (group > 0).then_some(group)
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
        let mut terminal = control.terminal.take().unwrap();
        let shell = self.pid;
        let fg = unsafe { libc::tcgetpgrp(terminal.master.as_raw_fd()) };
        #[cfg(not(target_os = "macos"))]
        let foreground = (fg > 0
            && fg != shell as libc::pid_t
            && terminal.foreground.write_all(&fg.to_ne_bytes()).is_ok())
        .then_some(terminal.foreground);
        #[cfg(target_os = "macos")]
        let foreground = if fg > 0 && fg != shell as libc::pid_t {
            // Register before giving the guard a group to signal.
            let wait = GuardExit::watch(terminal.guard_queue, terminal.guard);
            terminal
                .foreground
                .write_all(&fg.to_ne_bytes())
                .ok()
                .map(|()| wait)
        } else {
            let _ = terminal.foreground.write_all(&0i32.to_ne_bytes());
            None
        };
        signal_group(shell, libc::SIGHUP);
        // Wake both workers so they can release their ownership of the master.
        drop((terminal._wake, terminal.input, terminal.master));
        control.escalation = Some(thread::spawn(move || {
            thread::sleep(KILL_GRACE);
            #[cfg(not(target_os = "macos"))]
            if let Some(mut foreground) = foreground {
                // The guard closes its socket after it signals its own group.
                let _ = foreground.set_read_timeout(Some(KILL_GRACE));
                let _ = foreground.read(&mut [0]);
            }
            #[cfg(target_os = "macos")]
            if let Some(foreground) = foreground {
                foreground.wait(KILL_GRACE);
            }
            // The waiter reserves the shell's ID until this escalation finishes.
            signal_group(shell, libc::SIGKILL);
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
    let (wake, stop) = wake_channel().map_err(ProcessError::Io)?;
    // Teardown must be able to watch the guard even at the descriptor limit.
    #[cfg(target_os = "macos")]
    let guard_queue = apple::queue().map_err(ProcessError::Io)?;
    let (foreground, guard) = UnixStream::pair().map_err(ProcessError::Io)?;
    let guard_fd = guard.as_raw_fd();
    let fd_limit = fd_limit().map_err(ProcessError::Io)?;
    #[cfg(not(target_os = "macos"))]
    let (mut child, command) = start_child(spec, &slave, guard_fd, fd_limit)?;
    #[cfg(target_os = "macos")]
    let (mut child, foreground) = match start_child(spec, &slave, guard_fd, fd_limit) {
        Ok(child) => (child, foreground),
        Err(error) => {
            // Exec can fail after the guard starts. A foreign holder can hide EOF.
            let _ = (&foreground).write_all(&0i32.to_ne_bytes());
            return Err(error);
        }
    };
    #[cfg(test)]
    let read_delay = tests::pause_after_spawn();
    #[cfg(not(target_os = "macos"))]
    drop(command);
    drop(guard);

    let (input, pending) = mpsc::sync_channel(INPUT_CAPACITY);
    let (sender, events) = mpsc::sync_channel(OUTPUT_CAPACITY);
    let (status, exit) = mpsc::channel();
    let master = Arc::new(master);
    let control = Arc::new(Mutex::new(Control {
        terminal: Some(Terminal {
            _wake: wake,
            input,
            master: Arc::clone(&master),
            foreground,
            #[cfg(target_os = "macos")]
            guard: child.guard,
            #[cfg(target_os = "macos")]
            guard_queue,
        }),
        escalation: None,
    }));
    #[cfg(not(target_os = "macos"))]
    let stop = Arc::new(stop);
    let read_master = Arc::clone(&master);
    let read_stop = Arc::clone(&stop);
    thread::spawn(move || {
        #[cfg(test)]
        thread::sleep(read_delay);
        let final_output = read_output(&read_master, &read_stop, &sender);
        drop(slave);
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
            #[cfg(not(target_os = "macos"))]
            control.terminal.take();
            #[cfg(target_os = "macos")]
            if let Some(mut terminal) = control.terminal.take() {
                let _ = terminal.foreground.write_all(&0i32.to_ne_bytes());
            }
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
        handle: Handle { pid, control },
    })
}

#[cfg(not(target_os = "macos"))]
fn start_child(
    spec: &Spec,
    slave: &OwnedFd,
    guard_fd: RawFd,
    fd_limit: RawFd,
) -> Result<(Child, Command), ProcessError> {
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
            start_foreground_guard(guard_fd, fd_limit)
        });
    }
    let child = command.spawn().map_err(ProcessError::Spawn)?;
    Ok((child, command))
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

#[cfg(not(target_os = "macos"))]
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

fn start_foreground_guard(
    socket: RawFd,
    fd_limit: RawFd,
    #[cfg(target_os = "macos")] parent: libc::pid_t,
    #[cfg(target_os = "macos")] page: &apple::Page,
) -> io::Result<()> {
    // The guard must survive a hangup of the shell group before it joins the
    // foreground group. Restore the original mask in the exec'ing shell.
    let mut hup = mem::MaybeUninit::<libc::sigset_t>::uninit();
    let mut previous = mem::MaybeUninit::<libc::sigset_t>::uninit();
    unsafe {
        check(libc::sigemptyset(hup.as_mut_ptr()))?;
        check(libc::sigaddset(hup.as_mut_ptr(), libc::SIGHUP))?;
        check(libc::sigprocmask(
            libc::SIG_BLOCK,
            hup.as_ptr(),
            previous.as_mut_ptr(),
        ))?;
        let child = libc::fork();
        check(child)?;
        if child == 0 {
            // Reap the intermediate child before exec so the shell owns no guard child.
            match libc::fork() {
                #[cfg(not(target_os = "macos"))]
                0 => guard_foreground(socket, fd_limit),
                #[cfg(target_os = "macos")]
                0 => guard_foreground(socket, fd_limit, parent, page),
                -1 => libc::_exit(1),
                #[cfg(not(target_os = "macos"))]
                _ => libc::_exit(0),
                #[cfg(target_os = "macos")]
                guard => apple::await_guard(guard, page),
            }
        }
        check(libc::sigprocmask(
            libc::SIG_SETMASK,
            previous.as_ptr(),
            ptr::null_mut(),
        ))?;
        let mut status = 0;
        loop {
            match libc::waitpid(child, &mut status, 0) {
                -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
                -1 => return Err(io::Error::last_os_error()),
                _ if status == 0 => return Ok(()),
                #[cfg(not(target_os = "macos"))]
                _ => return Err(io::Error::other("could not start PTY foreground guard")),
                #[cfg(target_os = "macos")]
                _ => return Err(io::Error::from_raw_os_error(libc::EINVAL)),
            }
        }
    }
}

fn guard_foreground(
    socket: RawFd,
    fd_limit: RawFd,
    #[cfg(target_os = "macos")] parent: libc::pid_t,
    #[cfg(target_os = "macos")] page: &apple::Page,
) -> ! {
    unsafe {
        #[cfg(not(target_os = "macos"))]
        let group = {
            // This process does not exec. Release all inherited descriptors,
            // including CLOEXEC descriptors and Command's exec-error pipe.
            for fd in 0..fd_limit {
                if fd != socket {
                    libc::close(fd);
                }
            }
            let mut bytes = [0; mem::size_of::<libc::pid_t>()];
            let mut unread = bytes.as_mut_slice();
            while !unread.is_empty() {
                match libc::read(socket, unread.as_mut_ptr().cast(), unread.len()) {
                    0 => libc::_exit(0),
                    -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {
                        continue;
                    }
                    -1 => libc::_exit(1),
                    count => unread = &mut unread[count as usize..],
                }
            }
            libc::pid_t::from_ne_bytes(bytes)
        };
        #[cfg(target_os = "macos")]
        let group = match apple::guard_wait(socket, fd_limit, parent, page) {
            Some(group) => group,
            None => libc::_exit(0),
        };
        if group > 0 && libc::setpgid(0, group) == 0 {
            // setpgid can only join a group in this session. Membership pins
            // that group until this process signals it, even without its leader.
            libc::kill(0, libc::SIGHUP);
            let mut grace = libc::timespec {
                tv_sec: KILL_GRACE.as_secs() as _,
                tv_nsec: 0,
            };
            let mut remaining = mem::MaybeUninit::<libc::timespec>::uninit();
            while libc::nanosleep(&grace, remaining.as_mut_ptr()) == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {
                grace = remaining.assume_init();
            }
            libc::kill(0, libc::SIGKILL);
        }
        libc::_exit(0)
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

fn check(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// The stop descriptor wakes both I/O threads, even if neither consumes data.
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
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    use super::*;

    #[derive(Clone, Copy)]
    struct Pauses {
        after_spawn: Duration,
        before_read: Duration,
    }

    const NO_PAUSES: Pauses = Pauses {
        after_spawn: Duration::ZERO,
        before_read: Duration::ZERO,
    };

    thread_local! {
        // Per thread, so only a test that arms the seam sees its pauses.
        static PAUSES: Cell<Pauses> = const { Cell::new(NO_PAUSES) };
        static RESUMED: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    /// Hold the spawning thread between exec and the release of the
    /// parent's slave copies, then return the reader's delay before its
    /// first poll. Each arming applies to one spawn on this thread.
    pub(super) fn pause_after_spawn() -> Duration {
        let pauses = PAUSES.replace(NO_PAUSES);
        thread::sleep(pauses.after_spawn);
        RESUMED.set(Some(Instant::now()));
        pauses.before_read
    }

    struct Run {
        output: Vec<u8>,
        status: ExitStatus,
        release: Duration,
    }

    fn run_fast_exit(pauses: Pauses) -> Run {
        let dir = tempfile::tempdir().unwrap();
        PAUSES.set(pauses);
        // Exec the writer directly: on macOS a /bin/sh parent keeps the
        // slave referenced and hides the discarded-output close.
        let session = spawn(
            &Spec {
                program: "/usr/bin/printf".into(),
                args: ["hello"].map(Into::into).into(),
                cwd: dir.path().to_owned(),
                env: vec![],
                env_remove: vec!["ENV".into()],
            },
            Size { rows: 24, cols: 80 },
        )
        .unwrap();
        let release = RESUMED.take().unwrap().elapsed();
        let group = session.handle.pid as libc::pid_t;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut output = Vec::new();
        let status = loop {
            match session
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Output(bytes)) => output.extend(bytes),
                Ok(Event::Exited(status)) => break Ok(status),
                Err(error) => break Err(error),
            }
        };
        drop(session);
        assert_group_gone(group);
        let status = status.unwrap_or_else(|error| panic!("{error}; output so far {output:?}"));
        Run {
            output,
            status,
            release,
        }
    }

    // The child leads its own session and group, and the foreground guard
    // stays in that group until it exits, so ESRCH for the group covers both.
    fn assert_group_gone(group: libc::pid_t) {
        let deadline = Instant::now() + Duration::from_secs(5);
        for target in [group, -group] {
            while unsafe { libc::kill(target, 0) } == 0
                || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                assert!(Instant::now() < deadline, "process {target} survived");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn assert_complete(run: &Run) {
        assert_eq!(
            String::from_utf8_lossy(&run.output),
            "hello",
            "release took {:?}",
            run.release
        );
        assert_eq!(run.status, ExitStatus::Code(0));
    }

    #[test]
    fn a_handle_kill_after_the_shell_exited_signals_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let start = |script: &str| {
            spawn(
                &Spec {
                    program: "/bin/sh".into(),
                    args: ["-c", script].map(Into::into).into(),
                    cwd: dir.path().to_owned(),
                    env: vec![],
                    env_remove: vec!["ENV".into()],
                },
                Size { rows: 24, cols: 80 },
            )
            .unwrap()
        };
        let shell = start("exit 0");
        let mut handle = shell.handle();
        let shell_pid = handle.pid as libc::pid_t;
        let timeout = Duration::from_secs(5);
        assert!(matches!(
            shell.events().recv_timeout(timeout),
            Ok(Event::Exited(ExitStatus::Code(0)))
        ));
        assert_group_gone(shell_pid);

        let sentinel = start("trap 'exit 9' HUP; printf ready; read -r line");
        let sentinel_pid = sentinel.handle.pid;
        let mut ready = Vec::new();
        let deadline = Instant::now() + timeout;
        while ready != b"ready" {
            match sentinel
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Output(bytes)) => ready.extend(bytes),
                event => panic!("expected sentinel readiness, got {event:?}"),
            }
        }

        // Model reuse of the reaped shell's PID without waiting on the kernel allocator.
        handle.pid = sentinel_pid;
        handle.kill();
        sentinel.write(b"go\n").unwrap();
        let deadline = Instant::now() + timeout;
        let status = loop {
            match sentinel
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Event::Output(_) => {}
                Event::Exited(status) => break status,
            }
        };
        assert_group_gone(sentinel_pid as libc::pid_t);
        assert_eq!(status, ExitStatus::Code(0));
    }

    #[test]
    fn keeps_output_when_the_child_exits_before_spawn_returns() {
        assert_complete(&run_fast_exit(Pauses {
            after_spawn: Duration::from_millis(300),
            before_read: Duration::ZERO,
        }));
    }

    #[test]
    fn keeps_output_when_the_reader_starts_after_the_child_exits() {
        assert_complete(&run_fast_exit(Pauses {
            after_spawn: Duration::ZERO,
            before_read: Duration::from_millis(1500),
        }));
    }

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

    #[cfg(target_os = "macos")]
    #[test]
    fn wake_channel_wakes_every_poller_and_stays_signalled() {
        fn poll(stop: &OwnedFd, timeout: libc::c_int) -> bool {
            let mut fd = libc::pollfd {
                fd: stop.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut fd, 1, timeout) };
            assert!(ready >= 0, "{}", io::Error::last_os_error());
            fd.revents & libc::POLLIN != 0
        }

        let (wake, stop) = wake_channel().unwrap();
        assert!(!poll(&stop, 0));
        let start = std::sync::Barrier::new(3);
        thread::scope(|scope| {
            let poller = || {
                start.wait();
                poll(&stop, 5000)
            };
            let first = scope.spawn(poller);
            let second = scope.spawn(poller);
            start.wait();
            thread::sleep(Duration::from_millis(20));
            drop(wake);
            assert!(first.join().unwrap());
            assert!(second.join().unwrap());
        });
        assert!(poll(&stop, 0));
        assert!(poll(&stop, 0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn wake_channel_is_not_inherited_by_a_std_spawn() {
        // Keep the kqueue above the two descriptors Darwin ls opens itself.
        let _reserve = [
            std::fs::File::open("/dev/null").unwrap(),
            std::fs::File::open("/dev/null").unwrap(),
        ];
        let (_wake, stop) = wake_channel().unwrap();
        let output = std::process::Command::new("/bin/ls")
            .arg("/dev/fd")
            .output()
            .unwrap();
        assert!(output.status.success());
        let listed = String::from_utf8(output.stdout).unwrap();
        assert!(
            !listed
                .split_whitespace()
                .any(|fd| { fd.parse::<RawFd>().ok() == Some(stop.as_raw_fd()) }),
            "wake descriptor {} was inherited: {listed}",
            stop.as_raw_fd()
        );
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
            let control = session.handle.control.lock().unwrap();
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
