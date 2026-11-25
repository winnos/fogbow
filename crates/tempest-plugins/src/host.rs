use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot, watch},
    task::AbortHandle,
};

use crate::{Enablement, Plugin, PluginId, Registry, Store, StoreError};

mod supervisor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    pub handshake: Duration,
    pub request: Duration,
    pub shutdown: Duration,
    pub exit: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(10),
            request: Duration::from_secs(10),
            shutdown: Duration::from_secs(2),
            exit: Duration::from_secs(2),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostOptions {
    pub timeouts: Timeouts,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    State {
        plugin: PluginId,
        state: PluginState,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PluginState {
    Starting { pid: u32 },
    Running,
    Refused(Refusal),
    Crashed { reason: Crash, stderr: String },
    Stopped,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crash {
    Exited,
    Transport,
    HandshakeTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    IncompatibleProtocol,
}

#[derive(Debug)]
pub enum HostError {
    UnknownPlugin,
    NotEnabled,
    NoMain,
    AlreadyRunning,
    NotRunning,
    Store(StoreError),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPlugin => f.write_str("Unknown plugin"),
            Self::NotEnabled => f.write_str("Plugin is not enabled"),
            Self::NoMain => f.write_str("Plugin has no executable entry point"),
            Self::AlreadyRunning => f.write_str("Plugin is already running"),
            Self::NotRunning => f.write_str("Plugin is not running"),
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}

pub struct PluginHost {
    store: Store,
    options: HostOptions,
    runtime: Handle,
    shared: Arc<Shared>,
}

struct Shared {
    slots: Mutex<Slots>,
    events: mpsc::UnboundedSender<HostEvent>,
}

#[derive(Default)]
struct Slots {
    closing: bool,
    plugins: HashMap<PluginId, Slot>,
}

#[derive(Default)]
struct Slot {
    state: Option<PluginState>,
    supervisor: Option<Supervisor>,
    pgid: Option<u32>,
}

struct Supervisor {
    quit: Option<oneshot::Sender<()>>,
    abort: Option<AbortHandle>,
    done: watch::Receiver<()>,
}

impl Supervisor {
    fn stop(&mut self) -> watch::Receiver<()> {
        if let Some(quit) = self.quit.take() {
            let _ = quit.send(());
        }
        self.done.clone()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, id: &PluginId, state: PluginState, finished: bool) {
        let mut slots = self.lock();
        if slots.closing {
            return;
        }
        let slot = slots.plugins.get_mut(id).expect("reserved plugin slot");
        if finished {
            slot.supervisor = None;
        }
        slot.state = Some(state.clone());
        let _ = self.events.send(HostEvent::State {
            plugin: id.clone(),
            state,
        });
    }
}

impl PluginHost {
    /// Must be called inside a Tokio runtime with I/O and time enabled.
    pub fn new(store: Store, options: HostOptions) -> (Self, mpsc::UnboundedReceiver<HostEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let host = Self {
            store,
            options,
            runtime: Handle::current(),
            shared: Arc::new(Shared {
                slots: Mutex::default(),
                events,
            }),
        };
        (host, receiver)
    }

    pub fn start(&self, id: &PluginId) -> Result<(), HostError> {
        let registry = self.store.discover();
        let plugin = registry.get(id).ok_or(HostError::UnknownPlugin)?;
        self.start_plugin(plugin)
    }

    pub fn start_enabled(&self) -> Registry {
        let registry = self.store.discover();
        for plugin in registry.plugins() {
            let _ = self.start_plugin(plugin);
        }
        registry
    }

    fn start_plugin(&self, plugin: &Plugin) -> Result<(), HostError> {
        if plugin.enablement != Enablement::Enabled {
            return Err(HostError::NotEnabled);
        }
        let main = plugin.manifest.main.as_ref().ok_or(HostError::NoMain)?;
        let id = &plugin.manifest.id;
        let mut slots = self.shared.lock();
        let slot = slots.plugins.entry(id.clone()).or_default();
        if slot.supervisor.is_some() {
            return Err(HostError::AlreadyRunning);
        }

        // Claim the slot before the task can launch. Starting is published once it has a PID.
        let (quit_tx, quit) = oneshot::channel();
        let (done_tx, done) = watch::channel(());
        slot.state = None;
        let supervisor = slot.supervisor.insert(Supervisor {
            quit: Some(quit_tx),
            abort: None,
            done,
        });
        let task = self.runtime.spawn(supervisor::run(
            self.shared.clone(),
            id.clone(),
            main.clone(),
            plugin.root.clone(),
            supervisor::initialize_params(plugin, self.store.engine()),
            self.options.timeouts,
            quit,
        ));
        supervisor.abort = Some(task.abort_handle());

        let shared = self.shared.clone();
        let id = id.clone();
        self.runtime.spawn(async move {
            let state = match task.await {
                Ok(Ok(state)) => state,
                Ok(Err(error)) => PluginState::Failed(error.to_string()),
                Err(error) => PluginState::Failed(format!("Plugin supervisor: {error}")),
            };
            shared.update(&id, state, true);
            drop(done_tx);
        });
        Ok(())
    }

    pub fn state(&self, id: &PluginId) -> Option<PluginState> {
        let slots = self.shared.lock();
        slots.plugins.get(id)?.state.clone()
    }

    pub async fn stop(&self, id: &PluginId) {
        let done = {
            let mut slots = self.shared.lock();
            slots
                .plugins
                .get_mut(id)
                .and_then(|slot| slot.supervisor.as_mut())
                .map(Supervisor::stop)
        };
        if let Some(mut done) = done {
            let _ = done.changed().await;
        }
    }

    pub async fn shutdown(self) {
        let done: Vec<_> = self
            .shared
            .lock()
            .plugins
            .values_mut()
            .filter_map(|slot| slot.supervisor.as_mut())
            .map(Supervisor::stop)
            .collect();
        // Signal every supervisor before waiting for any of them.
        for mut done in done {
            let _ = done.changed().await;
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        let mut slots = self.shared.lock();
        // The same lock covers spawn and registration so neither can race past this sweep.
        slots.closing = true;
        for pgid in slots.plugins.values().filter_map(|slot| slot.pgid) {
            supervisor::kill_group(pgid);
        }
        for abort in slots
            .plugins
            .values()
            .filter_map(|slot| slot.supervisor.as_ref()?.abort.as_ref())
        {
            abort.abort();
        }
    }
}
