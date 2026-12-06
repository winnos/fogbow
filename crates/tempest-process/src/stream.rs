use std::{
    io::{self, Read},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    ProcessError, SpawnStdin, Spec,
    spawn::{Pipes, spawn_pipes},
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

    /// Force the group to exit and wait up to `timeout` for it to disappear.
    pub fn kill_now_and_wait(&self, timeout: Duration) {
        {
            let mut state = self.state.lock().unwrap();
            if *state != State::Exited {
                signal_group(self.pid, libc::SIGKILL);
                *state = State::Terminating;
            }
        }
        self.wait_for_exit(timeout);
    }

    /// Wait for the process group to exit without sending it a signal.
    pub fn wait_for_exit(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while unsafe { libc::killpg(self.pid as libc::pid_t, 0) } == 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        true
    }

    /// Return the process group leader's PID.
    pub fn pid(&self) -> u32 {
        self.pid
    }
}

/// Start a child in its own process group with no stdin.
pub fn spawn(spec: &Spec) -> Result<Running, ProcessError> {
    spawn_streams(spec, false)
}

/// Start a child with both output streams directed to the same pipe.
pub fn spawn_merged(spec: &Spec) -> Result<Running, ProcessError> {
    spawn_streams(spec, true)
}

fn spawn_streams(spec: &Spec, merged: bool) -> Result<Running, ProcessError> {
    let (wake, stop) = UnixStream::pair().map_err(ProcessError::Io)?;
    let Pipes {
        pid,
        stdout,
        stderr,
        ..
    } = spawn_pipes(spec, SpawnStdin::Null, merged).map_err(ProcessError::Spawn)?;
    let stdout = io::PipeReader::from(stdout);
    let killer = Killer {
        pid: pid.id(),
        state: Arc::new(Mutex::new(State::Running)),
    };
    let (sender, events) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let stop = Arc::new(stop);
    let stdout_sender = sender.clone();
    let stdout_stop = Arc::clone(&stop);
    let stdout = thread::spawn(move || drain(stdout, &stdout_stop, &stdout_sender, Event::Stdout));
    let stderr = stderr.map(|stderr| {
        let stderr_sender = sender.clone();
        thread::spawn(move || {
            drain(
                io::PipeReader::from(stderr),
                &stop,
                &stderr_sender,
                Event::Stderr,
            )
        })
    });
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
            pid.wait()
        };
        // Wake both drains even if a concurrent spawn inherited this socket.
        let _ = wake.shutdown(Shutdown::Write);
        drop(wake);
        let _ = stdout.join();
        if let Some(stderr) = stderr {
            let _ = stderr.join();
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn killer_pid_identifies_the_spawned_process_group_leader() {
        let running = spawn(&Spec {
            program: "/bin/sleep".into(),
            args: vec!["5".into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap();
        let killer = running.killer();
        let pid = killer.pid() as libc::pid_t;
        assert!(pid > 0);
        assert_eq!(unsafe { libc::getpgid(pid) }, pid);
        assert!(killer.kill());
        assert!(matches!(
            running.events().recv_timeout(Duration::from_secs(5)),
            Ok(Event::Exited(ExitStatus::Signal(libc::SIGTERM)))
        ));
    }
}
