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
    highlight, hover,
    lifecycle::{Connection, Encoding, Event as ServerEvent, Options, Server, ServerId, State},
    locations,
    progress::Progress,
    rpc::{TraceRecord, TraceSink},
    signature,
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
    Request {
        key: Option<DocumentKey>,
        version: u64,
        generation: u64,
        query: Query,
        reply: oneshot::Sender<Result<Answer, tempest_lsp::rpc::Error>>,
    },
    Save(DocumentKey),
    Close(DocumentKey),
}
#[derive(Clone, Debug)]
pub struct DefinitionTarget {
    pub key: DocumentKey,
    pub position: tempest_lsp::sync::Position,
    pub encoding: Encoding,
}
pub enum Query {
    Locations {
        kind: locations::Kind,
        byte: usize,
    },
    Hover {
        byte: usize,
    },
    Signature {
        byte: usize,
        trigger: signature::Trigger,
        active: Option<Arc<signature::Help>>,
    },
    Highlights {
        byte: usize,
    },
    DocumentSymbols,
    WorkspaceSymbols {
        text: String,
    },
}
#[derive(Debug)]
pub struct HoverAnswer {
    pub contents: Vec<hover::Markup>,
    pub range: Option<std::ops::Range<usize>>,
}
#[derive(Debug)]
pub struct SymbolNode {
    pub name: String,
    pub detail: Option<String>,
    pub kind: u32,
    pub deprecated: bool,
    pub range: std::ops::Range<usize>,
    pub selection: std::ops::Range<usize>,
    pub depth: u16,
}
#[derive(Debug)]
pub struct SymbolTarget {
    pub name: String,
    pub kind: u32,
    pub container: Option<String>,
    pub target: DefinitionTarget,
}
#[derive(Debug)]
pub enum Answer {
    Locations(Vec<DefinitionTarget>),
    Hover(Option<HoverAnswer>),
    Signature(Option<signature::Help>),
    Highlights(Vec<(std::ops::Range<usize>, highlight::Kind)>),
    DocumentSymbols {
        nodes: Vec<SymbolNode>,
        truncated: bool,
    },
    WorkspaceSymbols {
        rows: Vec<SymbolTarget>,
        truncated: bool,
    },
    Stale,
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
    pub request_timeout: std::time::Duration,
}
impl Default for Environment {
    fn default() -> Self {
        Self {
            request_timeout: std::time::Duration::from_secs(10),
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
                            let timeout = environment.request_timeout;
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
                                    Box::pin(tokio::time::timeout(timeout, request)),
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
                    Command::Request {
                        key,
                        version,
                        generation,
                        query,
                        mut reply,
                    } => {
                        let connection = documents
                            .connection()
                            .filter(|c| c.generation == generation)
                            .cloned();
                        let snapshot = key.as_ref().and_then(|key| {
                            (versions.get(key) == Some(&version))
                                .then(|| documents.buffer(key).map(Buffer::snapshot))
                                .flatten()
                        });
                        let workspace =
                            matches!(query, Query::WorkspaceSymbols { .. }) && key.is_none();
                        if let Some(connection) = connection
                            && (workspace || snapshot.is_some())
                        {
                            let timeout = environment.request_timeout;
                            tokio::spawn(async move {
                                let request = request(connection, key, snapshot, query);
                                let result = match select(
                                    Box::pin(tokio::time::timeout(timeout, request)),
                                    Box::pin(reply.closed()),
                                )
                                .await
                                {
                                    Either::Left((Ok(result), _)) => result,
                                    Either::Left((Err(_), _)) => {
                                        Err(tempest_lsp::rpc::Error::Protocol(
                                            "Language request timed out".into(),
                                        ))
                                    }
                                    Either::Right(_) => return,
                                };
                                let _ = reply.send(result);
                            });
                        } else {
                            let _ = reply.send(Ok(Answer::Stale));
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

fn byte_range(
    buffer: &Buffer,
    encoding: Encoding,
    range: tempest_lsp::sync::Range,
) -> std::ops::Range<usize> {
    #[cfg(test)]
    RANGE_POINT_QUERIES.with(|count| count.set(count.get() + 2));
    let start = encoding.byte(buffer, range.start);
    start..encoding.byte(buffer, range.end).max(start)
}

#[cfg(test)]
thread_local! {
    static RANGE_POINT_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RANGE_SCALARS_SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn byte_ranges(
    buffer: &Buffer,
    encoding: Encoding,
    ranges: &[tempest_lsp::sync::Range],
) -> Vec<std::ops::Range<usize>> {
    if ranges.len() == 1 {
        return vec![byte_range(buffer, encoding, ranges[0])];
    }
    // Protocol order need not order the endpoints (nested ranges are common).
    // Resolve each distinct position while walking each requested line once.
    let mut positions = ranges
        .iter()
        .flat_map(|range| [range.start, range.end])
        .map(|position| (position, 0))
        .collect::<Vec<_>>();
    positions.sort_unstable_by_key(|(position, _)| (position.line, position.character));
    positions.dedup_by_key(|(position, _)| (position.line, position.character));
    let mut first = 0;
    while first < positions.len() {
        let row = positions[first].0.line;
        let end = first + positions[first..].partition_point(|(position, _)| position.line == row);
        if row >= buffer.line_count() {
            for (_, byte) in &mut positions[first..end] {
                *byte = buffer.len_bytes();
            }
        } else {
            let line = buffer.line(row).unwrap();
            let mut characters = line.chunks().flat_map(str::chars).peekable();
            let mut column = 0;
            let mut byte = buffer.line_to_byte(row);
            for (position, converted) in &mut positions[first..end] {
                while let Some(&character) = characters.peek() {
                    let width = match encoding {
                        Encoding::Utf8 => character.len_utf8(),
                        Encoding::Utf16 => character.len_utf16(),
                    };
                    if character == '\n' || width > position.character.saturating_sub(column) {
                        break;
                    }
                    characters.next();
                    #[cfg(test)]
                    RANGE_SCALARS_SCANNED.with(|count| count.set(count.get() + 1));
                    column += width;
                    byte += character.len_utf8();
                }
                *converted = byte;
            }
        }
        first = end;
    }
    let lookup = |position: tempest_lsp::sync::Position| {
        let index = positions
            .binary_search_by_key(&(position.line, position.character), |(position, _)| {
                (position.line, position.character)
            })
            .unwrap();
        positions[index].1
    };
    ranges
        .iter()
        .map(|range| {
            let start = lookup(range.start);
            start..lookup(range.end).max(start)
        })
        .collect()
}
async fn request(
    connection: Connection,
    key: Option<DocumentKey>,
    buffer: Option<Buffer>,
    query: Query,
) -> Result<Answer, tempest_lsp::rpc::Error> {
    let encoding = connection.encoding;
    if let Query::WorkspaceSymbols { text } = query {
        let symbols = tempest_lsp::symbols::workspace(connection, text).await?;
        let truncated = symbols.len() > 500;
        let rows = symbols
            .into_iter()
            .take(500)
            .filter_map(|symbol| {
                Some(SymbolTarget {
                    name: symbol.name,
                    kind: symbol.kind,
                    container: symbol.container,
                    target: DefinitionTarget {
                        key: uri_to_key(&symbol.uri).ok()?,
                        position: symbol.range.start,
                        encoding,
                    },
                })
            })
            .collect();
        return Ok(Answer::WorkspaceSymbols { rows, truncated });
    }
    let (Some(key), Some(buffer)) = (key, buffer) else {
        return Ok(Answer::Stale);
    };
    let uri = tempest_lsp::sync::key_to_uri(&key)?;
    let position = |byte| encoding.position(&buffer, byte);
    Ok(match query {
        Query::Locations { kind, byte } => Answer::Locations(
            locations::request(connection, kind, uri, position(byte))
                .await?
                .into_iter()
                .filter_map(|target| {
                    Some(DefinitionTarget {
                        key: uri_to_key(&target.uri).ok()?,
                        position: target.range.start,
                        encoding,
                    })
                })
                .collect(),
        ),
        Query::Hover { byte } => Answer::Hover(
            hover::request(connection, uri, position(byte))
                .await?
                .map(|hover| HoverAnswer {
                    contents: hover.contents,
                    range: hover
                        .range
                        .map(|range| byte_range(&buffer, encoding, range)),
                }),
        ),
        Query::Signature {
            byte,
            trigger,
            active,
        } => Answer::Signature(
            signature::request(connection, uri, position(byte), trigger, active.as_deref()).await?,
        ),
        Query::Highlights { byte } => {
            let mut highlights = highlight::request(connection, uri, position(byte)).await?;
            highlights.sort_by_key(|h| {
                (
                    h.range.start.line,
                    h.range.start.character,
                    h.range.end.line,
                    h.range.end.character,
                )
            });
            let ranges = highlights
                .iter()
                .take(20_000)
                .map(|h| h.range)
                .collect::<Vec<_>>();
            let ranges = byte_ranges(&buffer, encoding, &ranges);
            Answer::Highlights(
                highlights
                    .into_iter()
                    .take(20_000)
                    .zip(ranges)
                    .map(|(h, range)| (range, h.kind))
                    .collect(),
            )
        }
        Query::DocumentSymbols => {
            let mut roots = tempest_lsp::symbols::document(connection, uri).await?;
            roots.sort_by_key(|s| (s.range.start.line, s.range.start.character));
            let mut pending: Vec<_> = roots.into_iter().rev().map(|s| (s, 0u16)).collect();
            let mut flattened = Vec::new();
            while flattened.len() < 50_000 {
                let Some((mut symbol, depth)) = pending.pop() else {
                    break;
                };
                symbol
                    .children
                    .sort_by_key(|s| (s.range.start.line, s.range.start.character));
                pending.extend(
                    std::mem::take(&mut symbol.children)
                        .into_iter()
                        .rev()
                        .map(|s| (s, depth.saturating_add(1))),
                );
                flattened.push((symbol, depth));
            }
            let ranges = flattened
                .iter()
                .flat_map(|(symbol, _)| [symbol.range, symbol.selection_range])
                .collect::<Vec<_>>();
            let mut ranges = byte_ranges(&buffer, encoding, &ranges).into_iter();
            let nodes = flattened
                .into_iter()
                .map(|(symbol, depth)| SymbolNode {
                    name: symbol.name,
                    detail: symbol.detail,
                    kind: symbol.kind,
                    deprecated: symbol.deprecated,
                    range: ranges.next().unwrap(),
                    selection: ranges.next().unwrap(),
                    depth,
                })
                .collect();
            Answer::DocumentSymbols {
                nodes,
                truncated: !pending.is_empty(),
            }
        }
        Query::WorkspaceSymbols { .. } => unreachable!(),
    })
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
