use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde_json::{Value, json};
use tempest_lsp::rpc::{self, Router};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot, watch},
    task::AbortHandle,
    time::timeout,
};

use crate::{Enablement, Plugin, PluginId, Registry, Store, StoreError, protocol::EXECUTE_COMMAND};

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
    Notification {
        plugin: PluginId,
        level: Level,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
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
    UndeclaredCommand,
    Timeout,
    Plugin { code: i64, message: String },
    Closed,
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
            Self::UndeclaredCommand => f.write_str("Command is not declared by the plugin"),
            Self::Timeout => f.write_str("Plugin request timed out"),
            Self::Plugin { code, message } => write!(f, "Plugin error {code}: {message}"),
            Self::Closed => f.write_str("Plugin transport is closed"),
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
    router: Option<Router>,
    commands: Vec<String>,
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

    fn update(&self, id: &PluginId, state: PluginState, finished: bool, router: Option<Router>) {
        let mut slots = self.lock();
        if slots.closing {
            return;
        }
        let slot = slots.plugins.get_mut(id).expect("reserved plugin slot");
        if finished {
            slot.supervisor = None;
        } else if let Some(supervisor) = &mut slot.supervisor {
            supervisor.router = router;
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
            router: None,
            commands: plugin
                .manifest
                .contributes
                .commands
                .iter()
                .map(|command| command.id.clone())
                .collect(),
        });
        let task = self.runtime.spawn(supervisor::run(
            self.shared.clone(),
            id.clone(),
            supervisor::Launch {
                main: main.clone(),
                root: plugin.root.clone(),
                host_version: self.store.engine().clone(),
                effective: plugin.granted.clone(),
            },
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
            shared.update(&id, state, true, None);
            drop(done_tx);
        });
        Ok(())
    }

    pub fn state(&self, id: &PluginId) -> Option<PluginState> {
        let slots = self.shared.lock();
        slots.plugins.get(id)?.state.clone()
    }

    pub async fn execute_command(
        &self,
        id: &PluginId,
        command: &str,
        args: Value,
    ) -> Result<Value, HostError> {
        let router = {
            let slots = self.shared.lock();
            let supervisor = slots
                .plugins
                .get(id)
                .and_then(|slot| slot.supervisor.as_ref())
                .ok_or(HostError::NotRunning)?;
            let router = supervisor.router.as_ref().ok_or(HostError::NotRunning)?;
            if !supervisor
                .commands
                .iter()
                .any(|declared| declared == command)
            {
                return Err(HostError::UndeclaredCommand);
            }
            router.clone()
        };

        let params = json!({ "command": command, "args": args });
        timeout(
            self.options.timeouts.request,
            router.request(EXECUTE_COMMAND, params),
        )
        .await
        .map_err(|_| HostError::Timeout)?
        .map_err(|error| match error {
            rpc::Error::Remote(error) => HostError::Plugin {
                code: error.code,
                message: error.message,
            },
            _ => HostError::Closed,
        })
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
