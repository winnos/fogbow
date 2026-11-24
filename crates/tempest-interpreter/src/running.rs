use std::{
    sync::{Arc, Condvar, Mutex, mpsc::Receiver},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Event, Killer, Limits, Running, Spec, Termination, collect};

const KILL_DEADLINE: Duration = Duration::from_secs(10);
const IMAGE_RETRY_WINDOW: Duration = Duration::from_secs(5);
const IMAGE_RETRY_DELAY: Duration = Duration::from_millis(500);

pub struct RemoteRunning {
    running: Running,
    killer: RemoteKiller,
}

impl RemoteRunning {
    pub(crate) fn with_remote(running: Running, spec: Spec, image_run: bool) -> Self {
        let killer = RemoteKiller {
            local: running.killer(),
            remote: Some(Arc::new(KillPlan {
                spec,
                image_run,
                state: Mutex::new(KillState::Idle),
                changed: Condvar::new(),
            })),
        };
        Self { running, killer }
    }

    pub fn events(&self) -> &Receiver<Event> {
        self.running.events()
    }

    pub fn killer(&self) -> RemoteKiller {
        self.killer.clone()
    }

    /// Returns true if no remote kill was requested or if it finished successfully.
    pub fn wait_remote_kill(&self, timeout: Duration) -> bool {
        let Some(remote) = &self.killer.remote else {
            return true;
        };
        let state = remote.state.lock().unwrap();
        let (state, _) = remote
            .changed
            .wait_timeout_while(state, timeout, |state| *state == KillState::Pending)
            .unwrap();
        matches!(*state, KillState::Idle | KillState::Finished(true))
    }
}

impl From<Running> for RemoteRunning {
    fn from(running: Running) -> Self {
        let killer = running.killer().into();
        Self { running, killer }
    }
}

impl Drop for RemoteRunning {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

#[derive(Clone)]
pub struct RemoteKiller {
    local: Killer,
    remote: Option<Arc<KillPlan>>,
}

struct KillPlan {
    spec: Spec,
    image_run: bool,
    state: Mutex<KillState>,
    changed: Condvar,
}

#[derive(PartialEq, Eq)]
enum KillState {
    Idle,
    Pending,
    Finished(bool),
}

impl RemoteKiller {
    /// Returns whether this call signalled a live local process and scheduled its remote kill.
    pub fn kill(&self) -> bool {
        let Some(remote) = &self.remote else {
            return self.local.kill();
        };
        // Publish the pending kill before a waiter can observe the local exit.
        let mut state = remote.state.lock().unwrap();
        if !self.local.kill() {
            return false;
        }
        *state = KillState::Pending;
        let plan = Arc::clone(remote);
        if thread::Builder::new()
            .name("tempest-remote-kill".into())
            .spawn(move || {
                let success = plan.execute();
                *plan.state.lock().unwrap() = KillState::Finished(success);
                plan.changed.notify_all();
            })
            .is_err()
        {
            *state = KillState::Finished(false);
            remote.changed.notify_all();
        }
        true
    }
}

impl From<Killer> for RemoteKiller {
    fn from(local: Killer) -> Self {
        Self {
            local,
            remote: None,
        }
    }
}

impl KillPlan {
    fn execute(&self) -> bool {
        let start = Instant::now();
        let deadline = start + KILL_DEADLINE;
        let retry_deadline = start + IMAGE_RETRY_WINDOW;
        loop {
            // This spec was prepared under trust and targets only this run.
            // Rechecking trust here could leave the remote workload running.
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let Ok(output) = collect(
                &self.spec,
                &[],
                remaining,
                Limits {
                    stdout: 64 * 1024,
                    stderr: 64 * 1024,
                },
                Termination::Immediate,
            ) else {
                return false;
            };
            let missing = b"No such container";
            let missing_container = self.image_run
                && output
                    .stderr
                    .windows(missing.len())
                    .any(|bytes| bytes == missing);
            if !missing_container {
                return output.code == Some(0);
            }
            let remaining = retry_deadline.saturating_duration_since(Instant::now());
            thread::sleep(IMAGE_RETRY_DELAY.min(remaining));
            if Instant::now() >= retry_deadline {
                return true;
            }
        }
    }
}
