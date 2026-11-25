use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    io, mem,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use futures_util::{
    FutureExt,
    future::{Either, select},
};
use serde_json::{Value, json};
use tempest_lsp::rpc::{self, Router};
use tempest_process::{ChildPid, PipedChild, SpawnStdin, Spec, spawn_clean};
use tokio::{
    io::AsyncReadExt,
    net::unix::pipe::{Receiver, Sender},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

use super::{Crash, HostEvent, HostOptions, Level, PluginState, Refusal, Shared, Timeouts};
use crate::{
    Capability, Enablement, Main, Plugin, PluginId, Store, Version,
    protocol::{
        CAPABILITY_DENIED, EXIT, HOST_BUSY, INITIALIZE, INITIALIZED, NOT_ADMITTED,
        PROTOCOL_VERSION, SHOW_NOTIFICATION, SHUTDOWN,
    },
};

const HOST_METHODS: [(&str, Capability); 1] = [(SHOW_NOTIFICATION, Capability::Notifications)];
const MAX_RESTART_DELAY: Duration = Duration::from_secs(30);

pub(super) struct Launch {
    main: Main,
    root: PathBuf,
    version: Version,
    effective: BTreeSet<Capability>,
    commands: Vec<String>,
}

impl Launch {
    pub(super) fn from_plugin(plugin: &Plugin) -> Option<Self> {
        Some(Self {
            main: plugin.manifest.main.clone()?,
            root: plugin.root.clone(),
            version: plugin.manifest.version.clone(),
            effective: plugin.granted.clone(),
            commands: plugin
                .manifest
                .contributes
                .commands
                .iter()
                .map(|command| command.id.clone())
                .collect(),
        })
    }
}

fn initialize_params(
    id: &PluginId,
    host_version: &Version,
    effective: &BTreeSet<Capability>,
) -> Value {
    let granted: Vec<_> = effective.iter().map(|cap| cap.as_str()).collect();
    json!({
        "protocolVersions": [PROTOCOL_VERSION],
        "hostVersion": host_version.as_str(),
        "pluginId": id.as_str(),
        "grantedCapabilities": granted,
    })
}

pub(super) async fn run(
    shared: Arc<Shared>,
    id: PluginId,
    mut launch: Launch,
    store: Store,
    options: HostOptions,
    mut quit: watch::Receiver<()>,
) -> io::Result<PluginState> {
    let policy = options.restart;
    let mut crashes = VecDeque::new();
    loop {
        let state = run_once(
            &shared,
            &id,
            &launch,
            store.engine(),
            options.timeouts,
            &mut quit,
        )
        .await?;
        let delay = {
            let mut slots = shared.lock();
            if shared.stopping(&quit) {
                return Ok(PluginState::Stopped);
            }
            if !matches!(state, PluginState::Crashed { .. }) {
                return Ok(state);
            }

            let now = Instant::now();
            while crashes
                .front()
                .is_some_and(|time| now.duration_since(*time) > policy.window)
            {
                crashes.pop_front();
            }
            crashes.push_back(now);
            let count = crashes.len();
            shared.update(&mut slots, &id, state, false, None);
            if count >= policy.max_crashes as usize {
                None
            } else {
                let mut delay = policy.base_delay.min(MAX_RESTART_DELAY);
                for _ in 1..count {
                    if delay.is_zero() || delay == MAX_RESTART_DELAY {
                        break;
                    }
                    delay = delay.saturating_mul(2).min(MAX_RESTART_DELAY);
                }
                shared.update(
                    &mut slots,
                    &id,
                    PluginState::Restarting { delay },
                    false,
                    None,
                );
                Some(delay)
            }
        };

        let Some(delay) = delay else {
            let shared = shared.clone();
            let cancelled = quit.clone();
            let persist = tokio::task::spawn_blocking(move || {
                store.mark_crash_disabled(&id, &launch.version, || {
                    let slots = shared.lock();
                    (!shared.stopping(&cancelled)).then_some(slots)
                })
            });
            let persisted = until_stopped(&mut quit, persist).await?.transpose()?;
            return Ok(if persisted == Some(true) {
                PluginState::CrashDisabled
            } else {
                PluginState::Stopped
            });
        };

        if matches!(
            select(Box::pin(quit.changed()), Box::pin(sleep(delay))).await,
            Either::Left(_)
        ) || shared.stopping(&quit)
        {
            return Ok(PluginState::Stopped);
        }
        let discovery = tokio::task::spawn_blocking({
            let store = store.clone();
            let id = id.clone();
            move || {
                let registry = store.discover();
                registry
                    .get(&id)
                    .filter(|plugin| plugin.enablement == Enablement::Enabled)
                    .and_then(Launch::from_plugin)
            }
        });
        let Some(next) = until_stopped(&mut quit, discovery).await?.flatten() else {
            return Ok(PluginState::Stopped);
        };
        if launch.version != next.version {
            crashes.clear();
        }
        launch = next;
    }
}

async fn until_stopped<T>(
    quit: &mut watch::Receiver<()>,
    task: JoinHandle<T>,
) -> io::Result<Option<T>> {
    match select(Box::pin(quit.changed()), task).await {
        Either::Left((_, task)) => {
            task.abort();
            Ok(None)
        }
        Either::Right((result, _)) => result.map(Some).map_err(io::Error::other),
    }
}

async fn run_once(
    shared: &Shared,
    id: &PluginId,
    launch: &Launch,
    host_version: &Version,
    timeouts: Timeouts,
    quit: &mut watch::Receiver<()>,
) -> io::Result<PluginState> {
    let spec = Spec {
        program: launch.main.command.clone(),
        args: launch.main.args.iter().map(Into::into).collect(),
        cwd: launch.root.clone(),
        env: vec![],
        env_remove: vec![],
    };
    let (mut process, stdin, stdout, stderr) = {
        let mut slots = shared.lock();
        if shared.stopping(quit) {
            return Ok(PluginState::Stopped);
        }
        let slot = slots.plugins.get_mut(id).expect("reserved plugin slot");
        let PipedChild {
            pid,
            stdin,
            stdout,
            stderr,
        } = spawn_clean(&spec, SpawnStdin::Piped)?;
        let leader = Leader::new(pid);
        slot.pgid = Some(leader.pgid);
        (
            RegisteredLeader {
                leader: Some(leader),
                shared,
                id,
            },
            stdin,
            stdout,
            stderr,
        )
    };

    let stdin = Sender::from_owned_fd(stdin.expect("piped plugin stdin"))?;
    let stdout = Receiver::from_owned_fd(stdout)?;
    let stderr = Receiver::from_owned_fd(stderr)?;
    let pid = process.leader.as_ref().expect("live leader").pgid;
    let exited = observe_exit(pid)?;
    shared.update(
        &mut shared.lock(),
        id,
        PluginState::Starting { pid },
        false,
        None,
    );
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let stderr = tokio::spawn(read_stderr_tail(stderr, tail.clone()));
    let (router, mut events) = Router::start(stdout, stdin, None);
    let admitted = Arc::new(AtomicBool::new(false));
    register_host_handlers(
        &router,
        id,
        &launch.effective,
        &shared.events,
        &admitted,
        quit,
    );
    let mut transport = Transport {
        router,
        stderr,
        admitted,
    };
    let router = &transport.router;

    let initialized = async {
        let initialize = initialize_params(id, host_version, &launch.effective);
        timeout(
            timeouts.handshake,
            handshake(router, initialize, &transport.admitted),
        )
        .await
        .unwrap_or(Err(End::HandshakeTimeout))
    };
    let end = match phase(quit, exited.clone(), initialized).await {
        Ok(Ok(())) if !shared.stopping(quit) => {
            shared.update(
                &mut shared.lock(),
                id,
                PluginState::Running,
                false,
                Some((router.clone(), launch.commands.clone())),
            );
            match phase(quit, exited.clone(), transport_closed(&mut events)).await {
                Ok(()) => End::Transport,
                Err(end) => end,
            }
        }
        Ok(Ok(())) => End::Stop,
        Ok(Err(end)) | Err(end) => end,
    };
    transport.admitted.store(false, Ordering::Release);
    let end = if shared.stopping(quit) {
        End::Stop
    } else {
        end
    };
    let end = match end {
        End::Transport => {
            // EOF can be visible before waitid can observe the exiting leader.
            match select(
                Box::pin(quit.changed()),
                Box::pin(timeout(timeouts.exit, exited.clone())),
            )
            .await
            {
                Either::Left(_) => End::Stop,
                Either::Right((Ok(result), _)) => End::from_exit(result),
                Either::Right((Err(_), _)) => End::Transport,
            }
        }
        end => end,
    };
    if matches!(end, End::Stop) {
        let _ = timeout(timeouts.shutdown, router.request(SHUTDOWN, Value::Null)).await;
        let _ = timeout(timeouts.exit, async {
            let _ = router.notify(EXIT, Value::Null).await;
            exited.clone().await
        })
        .await;
    }
    process.leader.as_ref().expect("live leader").kill();
    router.close();
    process.release(exited.await.is_ok());

    if shared.stopping(quit) {
        return Ok(PluginState::Stopped);
    }
    let reason = match end {
        End::Stop => return Ok(PluginState::Stopped),
        End::Refused => return Ok(PluginState::Refused(Refusal::IncompatibleProtocol)),
        End::ObserveFailed(error) => return Ok(PluginState::Failed(error)),
        End::Exited => Crash::Exited,
        End::Transport => Crash::Transport,
        End::HandshakeTimeout => Crash::HandshakeTimeout,
    };
    // Drain diagnostics written just before exit. An escaped descendant holding
    // stderr open must not prevent a crash report.
    let _ = select(
        Box::pin(quit.changed()),
        Box::pin(timeout(timeouts.exit, &mut transport.stderr)),
    )
    .await;
    if shared.stopping(quit) {
        return Ok(PluginState::Stopped);
    }
    let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
    let stderr = String::from_utf8_lossy(tail.make_contiguous()).into_owned();
    Ok(PluginState::Crashed { reason, stderr })
}

fn register_host_handlers(
    router: &Router,
    id: &PluginId,
    effective: &BTreeSet<Capability>,
    events: &mpsc::Sender<HostEvent>,
    admitted: &Arc<AtomicBool>,
    quit: &watch::Receiver<()>,
) {
    for (method, capability) in HOST_METHODS {
        let allowed = effective.contains(&capability);
        let plugin = id.clone();
        let events = events.clone();
        let admitted = admitted.clone();
        let quit = quit.clone();
        router.register_request_handler(method, move |params| {
            if !admitted.load(Ordering::Acquire) || quit.has_changed().unwrap_or(true) {
                return Err(rpc::ResponseError {
                    code: NOT_ADMITTED,
                    message: "plugin is not admitted".into(),
                    data: None,
                });
            }
            if !allowed {
                return Err(rpc::ResponseError {
                    code: CAPABILITY_DENIED,
                    message: "capability denied".into(),
                    data: Some(json!({"capability": capability.as_str(), "method": method})),
                });
            }

            let invalid = || rpc::ResponseError {
                code: -32602,
                message: "Invalid params".into(),
                data: None,
            };
            let level = match params.get("level").and_then(Value::as_str) {
                Some("info") => Level::Info,
                Some("warning") => Level::Warning,
                Some("error") => Level::Error,
                _ => return Err(invalid()),
            };
            let message = params
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            let queued = events.try_send(HostEvent::Notification {
                plugin: plugin.clone(),
                level,
                message: message.into(),
            });
            if matches!(queued, Err(mpsc::error::TrySendError::Full(_))) {
                return Err(rpc::ResponseError {
                    code: HOST_BUSY,
                    message: "host event queue is full".into(),
                    data: None,
                });
            }
            Ok(Value::Null)
        });
    }
}

enum End {
    Stop,
    Refused,
    Exited,
    Transport,
    HandshakeTimeout,
    ObserveFailed(String),
}

impl End {
    fn from_exit(result: Result<(), String>) -> Self {
        match result {
            Ok(()) => Self::Exited,
            Err(error) => Self::ObserveFailed(error),
        }
    }
}

async fn phase<T>(
    quit: &mut watch::Receiver<()>,
    exited: impl Future<Output = Result<(), String>>,
    action: impl Future<Output = T>,
) -> Result<T, End> {
    match select(
        Box::pin(quit.changed()),
        select(Box::pin(exited), Box::pin(action)),
    )
    .await
    {
        Either::Left(_) => Err(End::Stop),
        Either::Right((Either::Left((exit, _)), _)) => Err(End::from_exit(exit)),
        Either::Right((Either::Right((result, _)), _)) => Ok(result),
    }
}

async fn handshake(router: &Router, initialize: Value, admitted: &AtomicBool) -> Result<(), End> {
    let reply = match router.request(INITIALIZE, initialize).await {
        Ok(value) => value,
        Err(rpc::Error::Remote(_)) => return Err(End::Refused),
        Err(_) => return Err(End::Transport),
    };
    if reply.get("protocolVersion").and_then(Value::as_u64) != Some(u64::from(PROTOCOL_VERSION)) {
        return Err(End::Refused);
    }
    // A peer can call the host as soon as the writer sends the initialized frame.
    admitted.store(true, Ordering::Release);
    router
        .notify(INITIALIZED, json!({}))
        .await
        .map_err(|_| End::Transport)
}

async fn transport_closed(events: &mut mpsc::UnboundedReceiver<rpc::Event>) {
    while let Some(event) = events.recv().await {
        if let rpc::Event::Closed(_) = event {
            return;
        }
    }
}

struct Transport {
    router: Router,
    stderr: JoinHandle<()>,
    admitted: Arc<AtomicBool>,
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.admitted.store(false, Ordering::Release);
        self.router.close();
        self.stderr.abort();
    }
}

async fn read_stderr_tail(mut stderr: Receiver, tail: Arc<Mutex<VecDeque<u8>>>) {
    const TAIL_BYTES: usize = 64 * 1024;
    let mut chunk = [0; 4096];
    while let Ok(count @ 1..) = stderr.read(&mut chunk).await {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        let excess = (tail.len() + count).saturating_sub(TAIL_BYTES);
        tail.drain(..excess);
        tail.extend(&chunk[..count]);
    }
}

struct Leader {
    pid: Option<ChildPid>,
    pgid: u32,
}

impl Leader {
    fn new(pid: ChildPid) -> Self {
        Self {
            pgid: pid.id(),
            pid: Some(pid),
        }
    }

    fn kill(&self) {
        if let Some(pid) = &self.pid {
            kill_group(self.pgid);
            // The unreaped ChildPid keeps the leader's PID reserved too.
            unsafe { libc::kill(pid.id() as libc::pid_t, libc::SIGKILL) };
        }
    }
}

impl Drop for Leader {
    fn drop(&mut self) {
        self.kill();
        drop(self.pid.take());
    }
}

pub(super) fn kill_group(pgid: u32) {
    unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
}

struct RegisteredLeader<'a> {
    leader: Option<Leader>,
    shared: &'a Shared,
    id: &'a PluginId,
}

impl RegisteredLeader<'_> {
    fn release(&mut self, exited: bool) {
        let Some(mut leader) = self.leader.take() else {
            return;
        };
        // Prevent the host's kill sweep from seeing this PGID after reap.
        let mut slots = self.shared.lock();
        if exited && let Some(pid) = leader.pid.take() {
            // The group has been killed and the observer confirmed the leader exited.
            let _ = pid.wait();
        }
        drop(leader);
        slots
            .plugins
            .get_mut(self.id)
            .expect("reserved plugin slot")
            .pgid = None;
    }
}

impl Drop for RegisteredLeader<'_> {
    fn drop(&mut self) {
        self.release(false);
    }
}

fn observe_exit(pid: u32) -> io::Result<impl Future<Output = Result<(), String>> + Clone> {
    let (send, receive) = oneshot::channel();
    thread::Builder::new().spawn(move || {
        let _ = send.send(wait_for_exit(pid));
    })?;
    Ok(async move {
        receive
            .await
            .map_err(|error| format!("Plugin exit observer: {error}"))?
            .map_err(|error| format!("Plugin exit observer: {error}"))
    }
    .shared())
}

fn wait_for_exit(pid: u32) -> io::Result<()> {
    // Mirrors tempest_process::unix::observe_exit, which is crate-private.
    // WNOWAIT preserves the leader until the whole group has been signalled.
    loop {
        let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::ECHILD) => return Ok(()),
            _ => return Err(error),
        }
    }
}
