//! Session commands own snapshots; all I/O and serialization runs on its runtime thread.
use futures::future::{Either, select};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tempest_lsp::{
    lifecycle::{Connection, Encoding, Event as ServerEvent, Options, Server, ServerId, State},
    progress::Progress,
    rpc::{TraceRecord, TraceSink},
    sync::{Documents, uri_to_key},
};
use tempest_project::DocumentKey;
use tempest_text::{AppliedTransaction, Buffer};
use tokio::sync::{mpsc, oneshot};

pub enum Command {
    Open {
        key: DocumentKey,
        language: String,
        buffer: Buffer,
        version: u64,
    },
    Change {
        key: DocumentKey,
        records: Vec<AppliedTransaction>,
        version: u64,
    },
    Definition {
        key: DocumentKey,
        byte: usize,
        version: u64,
        generation: u64,
        reply: oneshot::Sender<Result<Option<DefinitionTarget>, tempest_lsp::rpc::Error>>,
    },
    Save(DocumentKey),
    Close(DocumentKey),
}
pub struct DefinitionTarget {
    pub key: DocumentKey,
    pub position: tempest_lsp::sync::Position,
    pub encoding: Encoding,
}
pub enum Event {
    State {
        server: ServerId,
        state: State,
        connection: Option<Connection>,
    },
    Progress(Progress),
    Synced {
        server: ServerId,
        key: DocumentKey,
        local: u64,
        protocol: i32,
    },
    Diagnostics {
        batch: tempest_lsp::diagnostics::Batch,
        key: DocumentKey,
        local: u64,
        buffer: Buffer,
        encoding: Encoding,
    },
    Error(String),
}

/// Read once per app window. Never accesses the filesystem on the UI thread.
#[derive(Clone)]
pub struct Environment {
    pub path: OsString,
    pub log: Option<PathBuf>,
    pub memory_mb: u32,
}
impl Default for Environment {
    fn default() -> Self {
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            log: std::env::var_os("TEMPEST_LSP_LOG").map(PathBuf::from),
            memory_mb: tempest_lsp::lifecycle::memory_limit(
                std::env::var("TEMPEST_TSSERVER_MAX_MEMORY_MB")
                    .ok()
                    .as_deref(),
            ),
        }
    }
}
pub struct Session {
    commands: mpsc::UnboundedSender<Command>,
    finished: oneshot::Receiver<()>,
    shutdown: oneshot::Sender<()>,
}
impl Session {
    pub fn start(
        root: PathBuf,
        trusted: bool,
        environment: Environment,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (commands, rx) = mpsc::unbounded_channel();
        let (events, incoming) = mpsc::unbounded_channel();
        let (done, finished) = oneshot::channel();
        let (shutdown, quit) = oneshot::channel();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match result {
                Ok(runtime) => runtime.block_on(async move {
                    let run = Box::pin(run(root, trusted, environment, rx, events));
                    if let Either::Right((_, run)) = select(run, quit).await {
                        // Let queued notifications and the lifecycle's three two-second
                        // shutdown stages finish; a non-reading peer cannot hold the owner.
                        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), run).await;
                    }
                }),
                Err(error) => {
                    let _ = events.send(Event::Error(error.to_string()));
                }
            }
            let _ = done.send(());
        });
        (
            Self {
                commands,
                finished,
                shutdown,
            },
            incoming,
        )
    }
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
    pub async fn shutdown(self) {
        drop(self.commands);
        let _ = self.shutdown.send(());
        let _ = self.finished.await;
    }
}
fn trace(path: Option<PathBuf>) -> std::io::Result<Option<TraceSink>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let file = Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?,
    );
    Ok(Some(Arc::new(move |record| {
        let value = match record {
            TraceRecord::Message { direction, message } => {
                serde_json::json!({"direction":format!("{direction:?}"), "message":message})
            }
            TraceRecord::Stderr(text) => serde_json::json!({"stderr":text}),
        };
        if let Err(error) = writeln!(file.lock().unwrap(), "{value}") {
            eprintln!("tempest-lsp-log-failed: {error}");
        }
    })))
}
async fn run(
    root: PathBuf,
    trusted: bool,
    environment: Environment,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
) {
    let uri = match tempest_lsp::sync::path_to_uri(&root) {
        Ok(uri) => uri,
        Err(error) => {
            let _ = events.send(Event::Error(error.to_string()));
            return;
        }
    };
    let mut options = Options::new(root.clone(), uri);
    options.memory_limit_mb = environment.memory_mb;
    options.path = environment.path.clone();
    match trace(environment.log) {
        Ok(sink) => options.trace = sink,
        Err(error) => {
            let _ = events.send(Event::Error(format!("trace log: {error}")));
        }
    }
    let discovery = tempest_lsp::discovery::discover(&root, trusted, &environment.path);
    let (mut server, mut incoming) = Server::start(discovery, options);
    let mut documents = Documents::new(server.id());
    let mut versions = HashMap::<DocumentKey, u64>::new();
    let acknowledge = |documents: &Documents, key: &DocumentKey, local| {
        if let Some(protocol) = documents.version(key) {
            let _ = events.send(Event::Synced {
                server: server.id(),
                key: key.clone(),
                local,
                protocol,
            });
        }
    };
    loop {
        let next = match select(Box::pin(commands.recv()), Box::pin(incoming.recv())).await {
            Either::Left((command, _)) => Either::Left(command),
            Either::Right((event, _)) => Either::Right(event),
        };
        match next {
            Either::Left(Some(command)) => {
                let result = match command {
                    Command::Open {
                        key,
                        language,
                        buffer,
                        version,
                    } => {
                        versions.insert(key.clone(), version);
                        let result = documents
                            .open(key.clone(), language, buffer)
                            .await
                            .map(|_| ());
                        acknowledge(&documents, &key, version);
                        result
                    }
                    Command::Change {
                        key,
                        records,
                        version,
                    } => {
                        let mut result = Ok(());
                        for record in records {
                            // Local snapshots must keep advancing even if this generation loses its pipe.
                            if let Err(error) = documents.change(&key, &record).await {
                                result = Err(error);
                                documents.disconnected();
                            }
                        }
                        versions.insert(key.clone(), version);
                        acknowledge(&documents, &key, version);
                        result
                    }
                    Command::Definition {
                        key,
                        byte,
                        version,
                        generation,
                        mut reply,
                    } => {
                        if let Some(connection) = documents.connection().cloned()
                            && connection.generation == generation
                            && versions.get(&key) == Some(&version)
                            && let Some(buffer) = documents.buffer(&key)
                        {
                            let position = connection.encoding.position(buffer, byte);
                            tokio::spawn(async move {
                                let request = async {
                                    let uri = tempest_lsp::sync::key_to_uri(&key)?;
                                    let encoding = connection.encoding;
                                    let targets =
                                        tempest_lsp::definition::request(connection, uri, position)
                                            .await?;
                                    targets
                                        .into_iter()
                                        .next()
                                        .map(|target| {
                                            Ok(DefinitionTarget {
                                                key: uri_to_key(&target.uri)?,
                                                position: target.range.start,
                                                encoding,
                                            })
                                        })
                                        .transpose()
                                };
                                let result = match select(
                                    Box::pin(tokio::time::timeout(
                                        std::time::Duration::from_secs(10),
                                        request,
                                    )),
                                    Box::pin(reply.closed()),
                                )
                                .await
                                {
                                    Either::Left((Ok(result), _)) => result,
                                    Either::Left((Err(_), _)) => {
                                        Err(tempest_lsp::rpc::Error::Protocol(
                                            "Definition request timed out".into(),
                                        ))
                                    }
                                    Either::Right(_) => return,
                                };
                                let _ = reply.send(result);
                            });
                        } else {
                            let _ = reply.send(Ok(None));
                        }
                        Ok(())
                    }
                    Command::Save(key) => documents.save(&key).await,
                    Command::Close(key) => {
                        versions.remove(&key);
                        documents.close(&key).await
                    }
                };
                if let Err(error) = result {
                    let _ = events.send(Event::Error(error.to_string()));
                }
            }
            Either::Left(None) => break,
            Either::Right(Some(event)) => match event {
                ServerEvent::State { server: id, state } => {
                    let mut connection = None;
                    match &state {
                        State::Ready { generation, .. } => {
                            if let Some(current) =
                                server.connection().filter(|c| c.generation == *generation)
                            {
                                match documents.ready(current.clone()).await {
                                    Ok(()) => {
                                        connection = Some(current);
                                        for (key, local) in &versions {
                                            acknowledge(&documents, key, *local);
                                        }
                                    }
                                    Err(error) => {
                                        documents.disconnected();
                                        let _ = events.send(Event::Error(error.to_string()));
                                    }
                                }
                            }
                            // A queued Ready from a dead generation cannot make the UI ready.
                            if connection.is_none() {
                                continue;
                            }
                        }
                        _ => documents.disconnected(),
                    }
                    let _ = events.send(Event::State {
                        server: id,
                        state,
                        connection,
                    });
                }
                ServerEvent::Progress(progress) => {
                    let _ = events.send(Event::Progress(progress));
                }
                ServerEvent::Diagnostics(batch) => {
                    if let Ok(key) = uri_to_key(&batch.uri)
                        && let (Some(buffer), Some(&local), Some(connection)) = (
                            documents.buffer(&key),
                            versions.get(&key),
                            documents.connection(),
                        )
                        && batch
                            .version
                            .is_none_or(|v| Some(v) == documents.version(&key))
                    {
                        let _ = events.send(Event::Diagnostics {
                            batch,
                            key,
                            local,
                            buffer: buffer.snapshot(),
                            encoding: connection.encoding,
                        });
                    }
                }
                _ => (),
            },
            Either::Right(None) => {
                // A terminal session cannot reopen. Release its snapshots now;
                // later UI commands are consumed and dropped until the owner quits.
                drop(documents);
                drop(versions);
                while commands.recv().await.is_some() {}
                break;
            }
        }
    }
    server.shutdown().await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Busy,
    Ready,
    Off,
}
#[derive(Default)]
pub struct Status {
    pub state: Option<State>,
    pub server: Option<ServerId>,
    pub connection: Option<Connection>,
    progress: Vec<Progress>,
}
impl Status {
    pub fn update(&mut self, event: &Event) {
        match event {
            Event::State {
                server,
                state,
                connection,
            } => {
                self.server = Some(*server);
                self.state = Some(state.clone());
                self.connection = connection.clone();
                if !matches!(state, State::Ready { .. }) {
                    self.progress.clear();
                }
            }
            Event::Progress(progress) if self.server == Some(progress.server) => {
                self.progress.retain(|p| p.token != progress.token);
                if !progress.done {
                    self.progress.push(progress.clone());
                }
            }
            _ => (),
        }
    }
    pub fn presentation(&self, trust: Option<bool>) -> (Mark, String) {
        if trust.is_none() {
            return (
                Mark::None,
                "TypeScript not started · waiting for trust".into(),
            );
        }
        if let Some(progress) = self.progress.last() {
            return (
                Mark::Busy,
                format!(
                    "TypeScript: {}{}",
                    progress.title,
                    progress
                        .percentage
                        .map(|p| format!(" · {p}%"))
                        .unwrap_or_default()
                ),
            );
        }
        match self.state.as_ref() {
            Some(State::Ready { .. }) => (Mark::Ready, "TypeScript ready".into()),
            Some(State::NotFound(_)) => (
                Mark::Off,
                "TypeScript server not found — npm i -g typescript-language-server typescript"
                    .into(),
            ),
            Some(State::Stopped(_)) => (Mark::Off, "TypeScript stopped".into()),
            Some(State::Starting) => (Mark::Busy, "TypeScript starting…".into()),
            None => (Mark::None, "TypeScript not started".into()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
