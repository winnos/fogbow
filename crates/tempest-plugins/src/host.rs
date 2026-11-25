use std::{
    collections::HashMap,
    fmt, io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tempest_lsp::rpc::{self, Router};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, OwnedMutexGuard, mpsc, watch},
    task::AbortHandle,
    time::timeout,
};

use crate::{
    Enablement, Plugin, PluginId, Registry, Source, Store, StoreError, protocol::EXECUTE_COMMAND,
};

mod supervisor;

const EVENT_CAPACITY: usize = 64;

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
    pub restart: RestartPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_crashes: u32,
    pub window: Duration,
    pub base_delay: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_crashes: 3,
            window: Duration::from_secs(5 * 60),
            base_delay: Duration::from_secs(1),
        }
    }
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
    Restarting { delay: Duration },
    CrashDisabled,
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
    lifecycle: Arc<AsyncMutex<()>>,
    options: HostOptions,
    runtime: Handle,
    shared: Arc<Shared>,
}

struct Shared {
    slots: Mutex<Slots>,
    closing: AtomicBool,
    events: mpsc::Sender<HostEvent>,
}

#[derive(Default)]
struct Slots {
    plugins: HashMap<PluginId, Slot>,
}

#[derive(Default)]
struct Slot {
    state: Option<PluginState>,
    supervisor: Option<Supervisor>,
    pgid: Option<u32>,
}

struct Supervisor {
    quit: Option<watch::Sender<()>>,
    abort: Option<AbortHandle>,
    done: watch::Receiver<()>,
    connection: Option<(Router, Vec<String>)>,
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

    fn stopping(&self, quit: &watch::Receiver<()>) -> bool {
        self.closing.load(Ordering::Acquire) || quit.has_changed().unwrap_or(true)
    }

    fn update(
        &self,
        slots: &mut Slots,
        id: &PluginId,
        state: PluginState,
        finished: bool,
        connection: Option<(Router, Vec<String>)>,
    ) {
        if self.closing.load(Ordering::Acquire) && state != PluginState::Stopped {
            return;
        }
        let slot = slots.plugins.get_mut(id).expect("reserved plugin slot");
        if finished {
            slot.supervisor = None;
        } else if let Some(supervisor) = &mut slot.supervisor {
            supervisor.connection = connection;
        }
        slot.state = Some(state.clone());
        let _ = self.events.try_send(HostEvent::State {
            plugin: id.clone(),
            state,
        });
    }
}

impl PluginHost {
    /// Must be called inside a Tokio runtime with I/O and time enabled.
    /// The receiver buffers up to 64 events. Read `state` for the latest state if the queue fills.
    pub fn new(store: Store, options: HostOptions) -> (Self, mpsc::Receiver<HostEvent>) {
        let (events, receiver) = mpsc::channel(EVENT_CAPACITY);
        let host = Self {
            store,
            lifecycle: Arc::new(AsyncMutex::new(())),
            options,
            runtime: Handle::current(),
            shared: Arc::new(Shared {
                slots: Mutex::default(),
                closing: AtomicBool::new(false),
                events,
            }),
        };
        (host, receiver)
    }

    pub async fn start(&self, id: &PluginId) -> Result<(), HostError> {
        let _lifecycle = self.lifecycle.lock().await;
        let registry = self.discover().await?;
        self.start_installed(&registry, id)
    }

    fn start_installed(&self, registry: &Registry, id: &PluginId) -> Result<(), HostError> {
        let plugin = registry.get(id).ok_or(HostError::UnknownPlugin)?;
        self.start_plugin(plugin)
    }

    pub async fn start_enabled(&self) -> Result<Registry, HostError> {
        let _lifecycle = self.lifecycle.lock().await;
        let registry = self.discover().await?;
        for plugin in registry.plugins() {
            let _ = self.start_plugin(plugin);
        }
        Ok(registry)
    }

    async fn discover(&self) -> Result<Registry, HostError> {
        let store = self.store.clone();
        store_task(move || Ok(store.discover())).await
    }

    fn start_plugin(&self, plugin: &Plugin) -> Result<(), HostError> {
        if plugin.enablement != Enablement::Enabled {
            return Err(HostError::NotEnabled);
        }
        let launch = supervisor::Launch::from_plugin(plugin).ok_or(HostError::NoMain)?;
        let id = &plugin.manifest.id;
        let mut slots = self.shared.lock();
        if self.shared.closing.load(Ordering::Acquire) {
            return Err(HostError::Closed);
        }
        let slot = slots.plugins.entry(id.clone()).or_default();
        if slot.supervisor.is_some() {
            return Err(HostError::AlreadyRunning);
        }

        // Claim the slot before the task can launch. Starting is published once it has a PID.
        let (quit_tx, quit) = watch::channel(());
        let (done_tx, done) = watch::channel(());
        slot.state = None;
        let supervisor = slot.supervisor.insert(Supervisor {
            quit: Some(quit_tx),
            abort: None,
            done,
            connection: None,
        });
        let task = self.runtime.spawn(supervisor::run(
            self.shared.clone(),
            id.clone(),
            launch,
            self.store.clone(),
            self.options,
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
            shared.update(&mut shared.lock(), &id, state, true, None);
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
            let (router, commands) = supervisor
                .connection
                .as_ref()
                .ok_or(HostError::NotRunning)?;
            if !commands.iter().any(|declared| declared == command) {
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

    pub async fn enable(&self, id: &PluginId) -> Result<(), HostError> {
        let lifecycle = self.lifecycle.clone().lock_owned().await;
        let (_lifecycle, registry) = self
            .stop_and_write(id, lifecycle, |store, id| {
                store.enable(id)?;
                Ok(store.discover())
            })
            .await?;
        match self.start_installed(&registry, id) {
            Err(HostError::NoMain) => Ok(()),
            result => result,
        }
    }

    pub async fn disable(&self, id: &PluginId) -> Result<(), HostError> {
        let lifecycle = self.lifecycle.clone().lock_owned().await;
        self.stop_and_write(id, lifecycle, Store::disable).await?;
        Ok(())
    }

    pub async fn uninstall(&self, id: &PluginId) -> Result<(), HostError> {
        let lifecycle = self.lifecycle.clone().lock_owned().await;
        if self
            .discover()
            .await?
            .get(id)
            .is_some_and(|plugin| plugin.source == Source::Bundled)
        {
            return Err(HostError::Store(StoreError::BundledNotUninstallable));
        }
        self.stop_and_write(id, lifecycle, Store::uninstall).await?;
        Ok(())
    }

    async fn stop_and_write<T: Send + 'static>(
        &self,
        id: &PluginId,
        lifecycle: OwnedMutexGuard<()>,
        write: impl FnOnce(&Store, &PluginId) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<(OwnedMutexGuard<()>, T), HostError> {
        self.stop(id).await;
        let store = self.store.clone();
        let id = id.clone();
        store_task(move || {
            // Keep starts serialized with the write even if its caller is cancelled.
            let result = write(&store, &id)?;
            Ok((lifecycle, result))
        })
        .await
    }

    pub async fn shutdown(self) {
        let done: Vec<_> = {
            let mut slots = self.shared.lock();
            self.shared.closing.store(true, Ordering::Release);
            slots
                .plugins
                .values_mut()
                .filter_map(|slot| slot.supervisor.as_mut())
                .map(Supervisor::stop)
                .collect()
        };
        // Signal every supervisor before waiting for any of them.
        for mut done in done {
            let _ = done.changed().await;
        }
    }
}

async fn store_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, HostError> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|error| HostError::Store(StoreError::Io(io::Error::other(error))))?
        .map_err(HostError::Store)
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        let slots = self.shared.lock();
        // The same lock covers spawn and registration so neither can race past this sweep.
        self.shared.closing.store(true, Ordering::Release);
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
