use std::sync::mpsc::Receiver;

use tempest_process::{Event, Killer, Running};

pub struct RemoteRunning {
    running: Running,
    killer: RemoteKiller,
}

impl RemoteRunning {
    pub fn events(&self) -> &Receiver<Event> {
        self.running.events()
    }

    pub fn killer(&self) -> RemoteKiller {
        self.killer.clone()
    }
}

impl From<Running> for RemoteRunning {
    fn from(running: Running) -> Self {
        let killer = running.killer().into();
        Self { running, killer }
    }
}

#[derive(Clone)]
pub struct RemoteKiller {
    local: Killer,
}

impl RemoteKiller {
    /// Returns whether this call signalled a live local process.
    pub fn kill(&self) -> bool {
        self.local.kill()
    }
}

impl From<Killer> for RemoteKiller {
    fn from(local: Killer) -> Self {
        Self { local }
    }
}
