//! A single stdio server, with one crash restart and explicit shutdown.
use crate::{
    capabilities::{self, ServerCapabilities},
    discovery::{Discovery, Found},
    rpc::{self, Router, TraceRecord, TraceSink},
};
use futures::future::{Either, select};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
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
#[derive(Clone, Debug, PartialEq)]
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
}
pub struct Options {
    pub root: PathBuf,
    pub path: std::ffi::OsString,
    pub root_uri: String,
    pub memory_limit_mb: u32,
    pub trace: Option<TraceSink>,
}
impl Options {
    pub fn new(root: PathBuf, root_uri: String) -> Self {
        Self {
            root,
            path: std::env::var_os("PATH").unwrap_or_default(),
            root_uri,
            memory_limit_mb: memory_limit(
                std::env::var("TEMPEST_TSSERVER_MAX_MEMORY_MB")
                    .ok()
                    .as_deref(),
            ),
            trace: None,
        }
    }
}
pub fn memory_limit(value: Option<&str>) -> u32 {
    value
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(4096)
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
    let mut init = json!({"maxTsServerMemory": options.memory_limit_mb.max(1)});
    if let Some(path) = &found.forced_tsserver_path {
        init["tsserver"] = json!({"path":path});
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
    router
        .notify(
            "workspace/didChangeConfiguration",
            json!({"settings":{"completions":{"completeFunctionCalls":true}}}),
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
struct ProcessGroup(u32);
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // The child starts a new group with its PID as PGID. Keep the guard
        // through graceful exit too: descendants may outlive their leader.
        unsafe {
            libc::kill(-(self.0 as libc::pid_t), libc::SIGKILL);
        }
    }
}
enum End {
    Quit,
    Failed(String),
}

fn launch_command(
    found: &Found,
    root: &std::path::Path,
    path: &std::ffi::OsStr,
) -> std::io::Result<Command> {
    let mut command = if found.forced_tsserver_path.is_some() {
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
    Ok(command)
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
        let mut command = match launch_command(&found, &options.root, &options.path) {
            Ok(command) => command,
            Err(error) => {
                state(State::Stopped(error.to_string()));
                return;
            }
        };
        #[cfg(unix)]
        command.process_group(0);
        let mut child = match command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                state(State::Stopped(error.to_string()));
                return;
            }
        };
        let process_id = child.id().unwrap();
        #[cfg(unix)]
        let _group = ProcessGroup(process_id);
        let (router, mut incoming) = Router::start(
            child.stdout.take().unwrap(),
            child.stdin.take().unwrap(),
            options.trace.clone(),
        );
        let progress = crate::progress::Tracker::new(id);
        progress.register(&router);
        let mut stderr = child.stderr.take().unwrap();
        let trace = options.trace.clone();
        let transport = Transport {
            router: router.clone(),
            stderr: tokio::spawn(async move {
                // Bounded chunks also drain a server that never writes a newline.
                let mut bytes = [0; 4096];
                while let Ok(count) = stderr.read(&mut bytes).await {
                    if count == 0 {
                        break;
                    }
                    if let Some(trace) = &trace {
                        trace(TraceRecord::Stderr(
                            String::from_utf8_lossy(&bytes[..count]).into_owned(),
                        ));
                    }
                }
            }),
        };
        let protocol = async {
            let (encoding, capabilities) = handshake(&router, &options, &found).await?;
            if let Some(forced) = &found.forced_tsserver_path {
                let expected = std::fs::read(
                    forced
                        .parent()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .join("package.json"),
                )
                .ok()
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
                            Some(rpc::Event::Closed(error)) => return Err(error),
                            None => return Err(rpc::Error::Closed),
                            _ => (),
                        }
                    }
                })
                .await
                .map_err(|_| rpc::Error::Protocol("TypeScript verification timed out".into()))??;
            }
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
            while let Some(event) = incoming.recv().await {
                match event {
                    rpc::Event::Notification { method, params } => {
                        if method == "$/progress" {
                            if let Some(update) = progress.update(params) {
                                let _ = events.send(Event::Progress(update));
                            }
                            continue;
                        }
                        let event = notification_event(id, method, params);
                        let _ = events.send(event);
                    }
                    rpc::Event::Closed(error) => return Err(error),
                }
            }
            Err::<(), _>(rpc::Error::Closed)
        };
        let end = {
            match select(
                Box::pin(protocol),
                Box::pin(select(&mut quit, Box::pin(child.wait()))),
            )
            .await
            {
                Either::Left((result, _)) => End::Failed(result.unwrap_err().to_string()),
                Either::Right((Either::Left(_), _)) => End::Quit,
                Either::Right((Either::Right((result, _)), _)) => {
                    End::Failed(format!("server exited: {result:?}"))
                }
            }
        };
        let was_ready = connection.lock().unwrap().take().is_some();
        for update in progress.stop() {
            let _ = events.send(Event::Progress(update));
        }
        if matches!(end, End::Quit) {
            if was_ready {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    router.request("shutdown", Value::Null),
                )
                .await;
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    router.notify("exit", Value::Null),
                )
                .await;
                if tokio::time::timeout(Duration::from_secs(2), child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.kill().await;
                }
            } else {
                let _ = child.kill().await;
            }
            drop(transport);
            state(State::Stopped("shutdown".into()));
            return;
        }
        drop(transport);
        let _ = child.kill().await;
        if generation == 2 {
            let End::Failed(reason) = end else {
                unreachable!()
            };
            state(State::Stopped(reason));
        }
    }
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
