use std::{
    io::{self, Read},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    process::Stdio,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

use crate::{
    ProcessError, Spec, close_inherited_fds_on_exec,
    unix::{KILL_GRACE, observe_exit, signal_group},
};

const CHUNK_BYTES: usize = 8192;
const CHANNEL_CAPACITY: usize = 64;
const FINAL_DRAIN_CHUNKS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitStatus {
    Code(i32),
    Signal(i32),
}

#[derive(Debug)]
pub enum Event {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exited(ExitStatus),
}

pub struct Running {
    events: Receiver<Event>,
    killer: Killer,
}

impl Running {
    /// Receive both streams followed by the exit status. Read regularly to let
    /// the child continue writing when the bounded channel fills.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    pub fn killer(&self) -> Killer {
        self.killer.clone()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

#[derive(Clone)]
pub struct Killer {
    pid: u32,
    state: Arc<Mutex<State>>,
}

#[derive(PartialEq)]
enum State {
    Running,
    Terminating,
    Exited,
}

impl Killer {
    /// Request group termination without waiting for the two-second grace
    /// period. Returns whether this call attempted to signal the group.
    pub fn kill(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if *state != State::Running {
            return false;
        }
        signal_group(self.pid, libc::SIGTERM);
        *state = State::Terminating;
        let killer = self.clone();
        thread::spawn(move || {
            thread::sleep(KILL_GRACE);
            let state = killer.state.lock().unwrap();
            if *state == State::Terminating {
                signal_group(killer.pid, libc::SIGKILL);
            }
        });
        true
    }
}

/// Start a child in its own process group with no stdin.
pub fn spawn(spec: &Spec) -> Result<Running, ProcessError> {
    let (wake, stop) = UnixStream::pair().map_err(ProcessError::Io)?;
    let mut command = spec.command();
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let close_fds = close_inherited_fds_on_exec().map_err(ProcessError::Io)?;
    // SAFETY: the hook only calls async-signal-safe functions before exec.
    unsafe { command.pre_exec(close_fds) };
    let mut child = command.spawn().map_err(ProcessError::Spawn)?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let killer = Killer {
        pid: child.id(),
        state: Arc::new(Mutex::new(State::Running)),
    };
    let (sender, events) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let stop = Arc::new(stop);
    let stdout_sender = sender.clone();
    let stdout_stop = Arc::clone(&stop);
    let stdout = thread::spawn(move || drain(stdout, &stdout_stop, &stdout_sender, Event::Stdout));
    let stderr_sender = sender.clone();
    let stderr = thread::spawn(move || drain(stderr, &stop, &stderr_sender, Event::Stderr));
    let waiter = killer.clone();
    thread::spawn(move || {
        let exited = observe_exit(waiter.pid, 0);
        let status = {
            let mut state = waiter.state.lock().unwrap();
            if matches!(exited, Ok(true)) {
                // Signal the group before reaping can let its ID be reused.
                signal_group(waiter.pid, libc::SIGKILL);
            }
            *state = State::Exited;
            child.wait()
        };
        // Wake both drains even if a concurrent spawn inherited this socket.
        let _ = wake.shutdown(Shutdown::Write);
        drop(wake);
        let _ = stdout.join();
        let _ = stderr.join();
        if let Ok(status) = status {
            let status = match status.code() {
                Some(code) => ExitStatus::Code(code),
                None => ExitStatus::Signal(status.signal().expect("Unix signal status")),
            };
            let _ = sender.send(Event::Exited(status));
        }
    });
    Ok(Running { events, killer })
}

fn drain(
    mut pipe: impl Read + AsRawFd,
    stop: &UnixStream,
    sender: &SyncSender<Event>,
    event: fn(Vec<u8>) -> Event,
) {
    let mut fds = [
        libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let mut timeout = -1;
    let mut remaining = FINAL_DRAIN_CHUNKS;
    let mut buffer = [0; CHUNK_BYTES];
    loop {
        match unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } {
            0 => break,
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
            -1 => break,
            _ => {}
        }
        if fds[1].revents != 0 {
            // An escaped descendant can keep either pipe open or keep writing.
            fds[1].fd = -1;
            timeout = 0;
        }
        if fds[0].revents == 0 {
            break;
        }
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => {
                if sender.send(event(buffer[..size].to_vec())).is_err() {
                    break;
                }
                if timeout == 0 {
                    remaining -= 1;
                    if remaining == 0 {
                        break;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}
