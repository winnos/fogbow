//! A single stdio server, with one crash restart and explicit shutdown.
use crate::{
    capabilities::{self, ServerCapabilities},
    discovery::{Discovery, Found},
    rpc::{self, Router, TraceRecord, TraceSink},
};
#[cfg(unix)]
use fogbow_process::{ChildPid, PipedChild, SpawnStdin, Spec, spawn_clean};
use futures::future::{Either, select};
use serde_json::{Value, json};
#[cfg(any(test, not(unix)))]
use std::process::Stdio;
use std::{
    ffi::{OsStr, OsString},
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
#[cfg(unix)]
use tokio::{
    net::unix::pipe::{Receiver, Sender},
    signal::unix::{Signal, SignalKind, signal},
};

#[cfg(target_os = "macos")]
mod process_tree;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ServerId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready { encoding: Encoding, generation: u64 },
    NotFound(String),
    Stopped(String),
}
#[derive(Debug, PartialEq)]
pub enum Event {
    Diagnostics(crate::diagnostics::Batch),
    Progress(crate::progress::Progress),
    State {
        server: ServerId,
        state: State,
    },
    TypeScriptVersion {
        server: ServerId,
        params: Value,
    },
    Notification {
        server: ServerId,
        method: String,
        params: Value,
    },
    ApplyEdit {
        server: ServerId,
        label: Option<String>,
        edit: crate::workspace_edit::WorkspaceEdit,
        responder: rpc::Responder,
    },
    RenameRequest {
        server: ServerId,
        uri: String,
        position: crate::sync::Position,
        responder: rpc::Responder,
    },
    InlayHintRefresh {
        server: ServerId,
    },
    Memory {
        server: ServerId,
        sample: crate::memory::Sample,
    },
    OutOfMemory {
        server: ServerId,
        limit_mb: u32,
    },
}
pub struct Options {
    pub root: PathBuf,
    pub path: std::ffi::OsString,
    pub root_uri: String,
    pub memory_limit_mb: u32,
    pub trace: Option<TraceSink>,
    pub initialization_options: Option<Value>,
    pub settings: Option<Value>,
    pub client_capabilities: Option<Value>,
    pub external_launch: bool,
    pub launch_args: Vec<std::ffi::OsString>,
    pub typescript_plugins: Vec<Value>,
    pub direct_args: Option<Vec<std::ffi::OsString>>,
    /// The server starts tools in process groups of their own.
    pub separate_child_groups: bool,
    /// Additional environment variables for the server and its children.
    pub launch_env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}
impl Options {
    pub fn new(root: PathBuf, root_uri: String) -> Self {
        Self {
            root,
            path: std::env::var_os("PATH").unwrap_or_default(),
            root_uri,
            memory_limit_mb: memory_override().unwrap_or(4096),
            trace: None,
            initialization_options: None,
            settings: None,
            client_capabilities: None,
            external_launch: false,
            launch_args: Vec::new(),
            typescript_plugins: Vec::new(),
            direct_args: None,
            separate_child_groups: false,
            launch_env: Vec::new(),
        }
    }
}
const MEMORY_ENV: &str = "FOGBOW_TSSERVER_MAX_MEMORY_MB";
const LEGACY_MEMORY_ENV: &str = "TEMPEST_TSSERVER_MAX_MEMORY_MB";

pub fn memory_override() -> Option<u32> {
    memory_override_with(|name| std::env::var_os(name))
}

fn memory_override_with(lookup: impl Fn(&str) -> Option<OsString>) -> Option<u32> {
    let value = fogbow_project::legacy::env_or_legacy(lookup, MEMORY_ENV, LEGACY_MEMORY_ENV);
    parse_memory_override(value.as_deref().and_then(OsStr::to_str))
}

#[cfg(test)]
#[path = "legacy_memory_env_tests.rs"]
mod legacy_memory_env_tests;

fn parse_memory_override(value: Option<&str>) -> Option<u32> {
    value
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
}

#[derive(Clone)]
pub struct Connection {
    pub router: Router,
    pub encoding: Encoding,
    pub capabilities: Arc<ServerCapabilities>,
    pub generation: u64,
    pub process_id: u32,
}
pub struct Server {
    id: ServerId,
    connection: Arc<Mutex<Option<Connection>>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}
impl Server {
    /// Requires a running tokio runtime. Discovery and startup never block the caller.
    pub fn start(discovery: Discovery, options: Options) -> (Self, mpsc::UnboundedReceiver<Event>) {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = ServerId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let connection = Arc::new(Mutex::new(None));
        let (events, rx) = mpsc::unbounded_channel();
        let (shutdown, quit) = oneshot::channel();
        let task = tokio::spawn(supervise(
            id,
            discovery,
            options,
            connection.clone(),
            events,
            quit,
        ));
        (
            Self {
                id,
                connection,
                shutdown: Some(shutdown),
                task: Some(task),
            },
            rx,
        )
    }
    pub fn id(&self) -> ServerId {
        self.id
    }
    /// A generation identifies one handshake, so consumers can re-open documents on restart.
    pub fn connection(&self) -> Option<Connection> {
        self.connection.lock().unwrap().clone()
    }
    pub async fn shutdown(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.lock().unwrap().take() {
            connection.router.close();
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn initialize_params(options: &Options, found: &Found) -> Value {
    let mut init = json!({});
    if options.memory_limit_mb != 0 {
        init["maxTsServerMemory"] = json!(options.memory_limit_mb);
    }
    if let Some(path) = found
        .forced_tsserver_path
        .as_ref()
        .or(found.tsserver_path.as_ref())
    {
        init["tsserver"] = json!({"path":path});
    }
    init["supportsMoveToFileCodeAction"] = json!(true);
    if !options.typescript_plugins.is_empty() {
        init["plugins"] = json!(options.typescript_plugins);
    }
    if options.initialization_options.is_some() || options.client_capabilities.is_some() {
        return crate::web::initialize_params(options, init);
    }
    json!({
        "processId": std::process::id(), "rootUri": options.root_uri,
        "capabilities": capabilities::client(),
        "initializationOptions":init
    })
}
async fn handshake(
    router: &Router,
    options: &Options,
    found: &Found,
) -> Result<(Encoding, ServerCapabilities), rpc::Error> {
    let result = router
        .request("initialize", initialize_params(options, found))
        .await?;
    let encoding = match result
        .pointer("/capabilities/positionEncoding")
        .and_then(Value::as_str)
    {
        None | Some("utf-16") => Encoding::Utf16,
        Some("utf-8") => Encoding::Utf8,
        Some(other) => {
            return Err(rpc::Error::Protocol(format!(
                "unsupported position encoding: {other}"
            )));
        }
    };
    router.notify("initialized", json!({})).await?;
    if let Some(settings) = &options.settings {
        router
            .notify(
                "workspace/didChangeConfiguration",
                json!({"settings": settings}),
            )
            .await?;
        return Ok((encoding, ServerCapabilities::parse(&result["capabilities"])));
    }
    router
        .notify(
            "workspace/didChangeConfiguration",
            crate::inlay_hints::configuration(&Default::default()),
        )
        .await?;
    Ok((encoding, ServerCapabilities::parse(&result["capabilities"])))
}
struct Transport {
    router: Router,
    stderr: JoinHandle<()>,
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.router.close();
        self.stderr.abort();
    }
}
#[cfg(unix)]
struct ServerChild {
    pid: Option<ChildPid>,
    exited: Signal,
    #[cfg(target_os = "macos")]
    separate_groups: Option<Arc<Mutex<process_tree::Groups>>>,
}
#[cfg(unix)]
impl ServerChild {
    fn id(&self) -> Option<u32> {
        self.pid.as_ref().map(ChildPid::id)
    }

    #[cfg(target_os = "macos")]
    fn remember_descendants(&self) {
        if let Some(pid) = self.id()
            && let Some(groups) = &self.separate_groups
        {
            groups.lock().unwrap().extend_from(pid);
        }
    }

    fn kill_groups(&mut self) -> Vec<u32> {
        #[cfg(target_os = "macos")]
        self.remember_descendants();
        if let Some(pid) = self.id() {
            // Keep the leader unreaped while signaling its process group.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
        #[cfg(target_os = "macos")]
        if let Some(groups) = &self.separate_groups {
            return groups.lock().unwrap().kill_recorded();
        }
        Vec::new()
    }

    fn has_exited(pid: u32) -> io::Result<bool> {
        loop {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // Observe exit without releasing the group ID. Descendants may
            // still hold the protocol pipes open after their leader exits.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                )
            };
            if result == 0 {
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    async fn observe_exit(&mut self) -> io::Result<()> {
        let pid = self.id().expect("running language server");
        #[cfg(target_os = "macos")]
        let mut sampling = self.separate_groups.as_ref().map(|groups| {
            let mut interval = tokio::time::interval(Duration::from_millis(250));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            (groups, interval)
        });
        while !Self::has_exited(pid)? {
            let exited = self.exited.recv();
            #[cfg(target_os = "macos")]
            let exited = if let Some((groups, sampling)) = &mut sampling {
                match select(Box::pin(exited), Box::pin(sampling.tick())).await {
                    Either::Left((signal, _)) => signal,
                    Either::Right(_) => {
                        groups.lock().unwrap().extend_from(pid);
                        continue;
                    }
                }
            } else {
                exited.await
            };
            #[cfg(not(target_os = "macos"))]
            let exited = exited.await;
            exited.ok_or_else(|| io::Error::other("language-server exit listener closed"))?;
        }
        Ok(())
    }

    async fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.observe_exit().await?;
        let groups = self.kill_groups();
        let status = self.pid.take().unwrap().wait();
        self.wait_for_groups(groups).await;
        status
    }

    async fn kill(&mut self) -> io::Result<()> {
        let groups = self.kill_groups();
        if let Some(pid) = self.pid.take() {
            tokio::task::spawn_blocking(move || pid.wait())
                .await
                .map_err(io::Error::other)??;
        }
        self.wait_for_groups(groups).await;
        Ok(())
    }

    async fn wait_for_groups(&mut self, groups: Vec<u32>) {
        let groups = groups.into_iter();
        #[cfg(target_os = "macos")]
        let groups = groups.chain(
            self.separate_groups
                .take()
                .into_iter()
                .flat_map(|groups| groups.lock().unwrap().kill_orphaned()),
        );
        futures::future::join_all(groups.map(wait_for_group_exit)).await;
    }
}
#[cfg(unix)]
impl Drop for ServerChild {
    fn drop(&mut self) {
        self.kill_groups();
    }
}
enum End {
    Quit,
    Failed(String),
    Exited,
}

fn launch_command(found: &Found, options: &Options) -> std::io::Result<Command> {
    let (root, path) = (&options.root, &options.path);
    if let Some(args) = &options.direct_args {
        let mut command = if options.external_launch {
            let root = root.canonicalize()?;
            let executable = found.command.canonicalize()?;
            if executable.starts_with(&root) {
                return Err(io::Error::other(
                    "Language server is inside untrusted folder",
                ));
            }
            let mut command = Command::new(&executable);
            command
                .current_dir(
                    executable
                        .parent()
                        .ok_or_else(|| io::Error::other("Language server parent is unavailable"))?,
                )
                .env("PATH", crate::discovery::external_path(&root, path))
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH");
            command
        } else {
            let mut command = Command::new(&found.command);
            command.current_dir(root).env("PATH", path);
            command
        };
        command.args(args);
        command.envs(options.launch_env.iter().map(|(name, value)| (name, value)));
        return Ok(command);
    }
    let mut command = if options.external_launch || found.forced_tsserver_path.is_some() {
        let root = root.canonicalize()?;
        let path = crate::discovery::external_path(&root, path);
        let node = crate::discovery::external_node(&root, &path)
            .ok_or_else(|| std::io::Error::other("No external Node.js on PATH"))?;
        let script = found.command.canonicalize()?;
        if script.starts_with(&root) {
            return Err(std::io::Error::other(
                "Language server is inside untrusted folder",
            ));
        }
        let mut command = Command::new(node);
        command
            .arg(&script)
            .current_dir(script.parent().unwrap())
            .env("PATH", path)
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH");
        command
    } else {
        let mut command = Command::new(&found.command);
        command.current_dir(root).env("PATH", path);
        command
    };
    command.arg("--stdio");
    command.args(&options.launch_args);
    command.envs(options.launch_env.iter().map(|(name, value)| (name, value)));
    Ok(command)
}

#[cfg(unix)]
fn spawn_server(command: Command) -> io::Result<(ServerChild, Sender, Receiver, Receiver)> {
    let command = command.as_std();
    let mut spec = Spec {
        program: command.get_program().into(),
        args: command.get_args().map(Into::into).collect(),
        cwd: command
            .get_current_dir()
            .expect("language-server cwd")
            .into(),
        env: Vec::new(),
        env_remove: Vec::new(),
    };
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            spec.env.push((name.into(), value.into()));
        } else {
            spec.env_remove.push(name.into());
        }
    }
    let exited = signal(SignalKind::child())?;
    let PipedChild {
        pid,
        stdin,
        stdout,
        stderr,
    } = spawn_clean(&spec, SpawnStdin::Piped)?;
    let child = ServerChild {
        pid: Some(pid),
        exited,
        #[cfg(target_os = "macos")]
        separate_groups: None,
    };
    let stdin = Sender::from_owned_fd(stdin.expect("piped language-server stdin"))?;
    let stdout = Receiver::from_owned_fd(stdout)?;
    let stderr = Receiver::from_owned_fd(stderr)?;
    Ok((child, stdin, stdout, stderr))
}

#[cfg(not(unix))]
fn spawn_server(
    mut command: Command,
) -> io::Result<(
    tokio::process::Child,
    tokio::process::ChildStdin,
    tokio::process::ChildStdout,
    tokio::process::ChildStderr,
)> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    Ok((child, stdin, stdout, stderr))
}

async fn supervise(
    id: ServerId,
    discovery: Discovery,
    options: Options,
    connection: Arc<Mutex<Option<Connection>>>,
    events: mpsc::UnboundedSender<Event>,
    mut quit: oneshot::Receiver<()>,
) {
    let state = |state| {
        let _ = events.send(Event::State { server: id, state });
    };
    let Discovery::Found(found) = discovery else {
        if let Discovery::NotFound(reason) = discovery {
            state(State::NotFound(reason));
        }
        return;
    };
    for generation in 1..=2 {
        state(State::Starting);
        let (mut child, stdin, stdout, mut stderr) =
            match launch_command(&found, &options).and_then(spawn_server) {
                Ok(process) => process,
                Err(error) => {
                    state(State::Stopped(error.to_string()));
                    return;
                }
            };
        let process_id = child.id().unwrap();
        #[cfg(target_os = "macos")]
        let remember_descendants = {
            let groups = options
                .separate_child_groups
                .then(Arc::<Mutex<process_tree::Groups>>::default);
            child.separate_groups.clone_from(&groups);
            move || {
                if let Some(groups) = &groups {
                    groups.lock().unwrap().extend_from(process_id);
                }
            }
        };
        let (router, mut incoming) = Router::start(stdout, stdin, options.trace.clone());
        let progress = crate::progress::Tracker::new(id);
        progress.register(&router);
        register_refactor_requests(&router, id, &events);
        crate::inlay_hints::register(&router, id, &events);
        crate::web::register_requests(&router, options.settings.as_ref());
        let trace = options.trace.clone();
        let observer = Arc::new(Mutex::new(crate::crash::Observer::default()));
        let stderr_observer = observer.clone();
        let mut transport = Transport {
            router: router.clone(),
            stderr: tokio::spawn(async move {
                // Bounded chunks also drain a server that never writes a newline.
                let mut bytes = [0; 4096];
                while let Ok(count) = stderr.read(&mut bytes).await {
                    if count == 0 {
                        break;
                    }
                    stderr_observer.lock().unwrap().stderr(&bytes[..count]);
                    if let Some(trace) = &trace {
                        trace(TraceRecord::Stderr(
                            String::from_utf8_lossy(&bytes[..count]).into_owned(),
                        ));
                    }
                }
            }),
        };
        let peak_child = Arc::new(AtomicU64::new(0));
        let mut memory_watch = None;
        let protocol = async {
            let (encoding, capabilities) = handshake(&router, &options, &found).await?;
            if let Some(forced) = &found.forced_tsserver_path {
                let expected = forced
                    .ancestors()
                    .nth(2)
                    .and_then(|package| std::fs::read(package.join("package.json")).ok())
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .and_then(|value| value["version"].as_str().map(str::to_owned))
                    .ok_or_else(|| {
                        rpc::Error::Protocol("Cannot verify forced TypeScript version".into())
                    })?;
                tokio::time::timeout(Duration::from_secs(3), async {
                    loop {
                        match incoming.recv().await {
                            Some(rpc::Event::Notification { method, params })
                                if method == "$/typescriptVersion" =>
                            {
                                if params["source"] != "user-setting"
                                    || params["version"] != expected
                                {
                                    return Err(rpc::Error::Protocol(
                                        "Untrusted server did not use forced TypeScript".into(),
                                    ));
                                }
                                let _ = events.send(notification_event(id, method, params));
                                return Ok(());
                            }
                            Some(rpc::Event::Notification { method, params }) => {
                                crate::crash::Observer::notification(&observer, &method, &params);
                            }
                            Some(rpc::Event::Closed(error)) => {
                                incoming.close();
                                return Err(error);
                            }
                            None => return Err(rpc::Error::Closed),
                        }
                    }
                })
                .await
                .map_err(|_| rpc::Error::Protocol("TypeScript verification timed out".into()))??;
            }
            #[cfg(target_os = "macos")]
            remember_descendants();
            *connection.lock().unwrap() = Some(Connection {
                router: router.clone(),
                encoding,
                capabilities: Arc::new(capabilities),
                generation,
                process_id,
            });
            state(State::Ready {
                encoding,
                generation,
            });
            memory_watch = crate::memory::watch(process_id, id, events.clone(), peak_child.clone());
            while let Some(event) = incoming.recv().await {
                match event {
                    rpc::Event::Notification { method, params } => {
                        crate::crash::Observer::notification(&observer, &method, &params);
                        if method == "$/progress" {
                            #[cfg(target_os = "macos")]
                            if params["value"]["kind"] == "begin" {
                                remember_descendants();
                            }
                            if let Some(update) = progress.update(params) {
                                let _ = events.send(Event::Progress(update));
                            }
                            continue;
                        }
                        let event = notification_event(id, method, params);
                        let _ = events.send(event);
                    }
                    rpc::Event::Closed(error) => {
                        incoming.close();
                        return Err(error);
                    }
                }
            }
            Err::<(), _>(rpc::Error::Closed)
        };
        let end = {
            // Prefer the observed exit to protocol work when both are ready.
            // Keep the leader unreaped until the pipes have been drained.
            let exit = async {
                #[cfg(unix)]
                {
                    child.observe_exit().await
                }
                #[cfg(not(unix))]
                {
                    child.wait().await.map(|_| ())
                }
            };
            match select(
                Box::pin(select(&mut quit, Box::pin(exit))),
                Box::pin(protocol),
            )
            .await
            {
                Either::Left((Either::Left(_), _)) => End::Quit,
                Either::Left((Either::Right((Ok(()), _)), _)) => End::Exited,
                Either::Left((Either::Right((Err(error), _)), _)) => {
                    End::Failed(format!("server exited: {error:?}"))
                }
                Either::Right((result, _)) => End::Failed(result.unwrap_err().to_string()),
            }
        };
        if let Some(watch) = memory_watch {
            watch.stop().await;
        }
        let was_ready = connection.lock().unwrap().take().is_some();
        for update in progress.stop() {
            let _ = events.send(Event::Progress(update));
        }
        if matches!(end, End::Quit) {
            #[cfg(target_os = "macos")]
            child.remember_descendants();
            if was_ready {
                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                    let _ = router.request("shutdown", Value::Null).await;
                    let _ = router.notify("exit", Value::Null).await;
                    let _ = child.wait().await;
                })
                .await;
            }
            let _ = child.kill().await;
            #[cfg(unix)]
            wait_for_group_exit(process_id).await;
            drop(transport);
            state(State::Stopped("shutdown".into()));
            return;
        }
        crate::crash::drain(&observer, &mut incoming, &mut transport.stderr).await;
        let limit_mb = options.memory_limit_mb;
        let out_of_memory = crate::crash::Observer::classify(
            &observer,
            peak_child.load(Ordering::Relaxed),
            limit_mb,
            options.trace.as_ref(),
        );
        drop(transport);
        if out_of_memory {
            let _ = child.kill().await;
            #[cfg(unix)]
            wait_for_group_exit(process_id).await;
            let _ = events.send(Event::OutOfMemory {
                server: id,
                limit_mb,
            });
            state(State::Stopped("out of memory".into()));
            return;
        }
        let reason = match end {
            End::Exited => format!("server exited: {:?}", child.wait().await),
            End::Failed(reason) => reason,
            End::Quit => unreachable!(),
        };
        let _ = child.kill().await;
        if generation == 2 {
            state(State::Stopped(reason));
        }
    }
}

#[cfg(unix)]
async fn wait_for_group_exit(pid: u32) {
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if unsafe { libc::killpg(pid as libc::pid_t, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

pub(crate) fn notification_event(server: ServerId, method: String, params: Value) -> Event {
    if method == "textDocument/publishDiagnostics" {
        if let Ok(batch) = crate::diagnostics::parse(server, params.clone()) {
            return Event::Diagnostics(batch);
        }
    } else if method == "$/typescriptVersion" {
        return Event::TypeScriptVersion { server, params };
    }
    Event::Notification {
        server,
        method,
        params,
    }
}

#[cfg(test)]
mod tests;

fn register_refactor_requests(
    router: &Router,
    server: ServerId,
    events: &mpsc::UnboundedSender<Event>,
) {
    #[derive(serde::Deserialize)]
    struct ApplyEditParams {
        label: Option<String>,
        edit: Value,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RenameParams {
        text_document: TextDocument,
        position: crate::sync::Position,
    }
    #[derive(serde::Deserialize)]
    struct TextDocument {
        uri: String,
    }
    let invalid = |message| {
        Err(rpc::ResponseError {
            code: -32602,
            message,
            data: None,
        })
    };

    let apply_events = events.clone();
    router.register_deferred_request_handler(
        "workspace/applyEdit",
        Ok(json!({"applied":false,"failureReason":"cancelled"})),
        move |params, responder| {
            let params: ApplyEditParams = match serde_json::from_value(params) {
                Ok(params) => params,
                Err(error) => return responder.respond(invalid(error.to_string())),
            };
            match crate::workspace_edit::parse(&params.edit) {
                Ok(edit) => {
                    let _ = apply_events.send(Event::ApplyEdit {
                        server,
                        label: params.label,
                        edit,
                        responder,
                    });
                }
                Err(error) => responder.respond(invalid(error.to_string())),
            }
        },
    );

    let rename_events = events.clone();
    router.register_deferred_request_handler(
        "_typescript.rename",
        Err(rpc::ResponseError {
            code: -32800,
            message: "cancelled".into(),
            data: None,
        }),
        move |params, responder| match serde_json::from_value::<RenameParams>(params) {
            Ok(params) => {
                let _ = rename_events.send(Event::RenameRequest {
                    server,
                    uri: params.text_document.uri,
                    position: params.position,
                    responder,
                });
            }
            Err(error) => responder.respond(invalid(error.to_string())),
        },
    );
}
