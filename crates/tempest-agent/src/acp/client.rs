use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    path::{Path, PathBuf},
    pin::pin,
    process::ExitStatus,
    task::Poll,
};

use futures::FutureExt;
use serde_json::{Value, json};
use tempest_lsp::rpc::{Error, Event, Router};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout, timeout_at},
};

use crate::{
    claude::edit::file_text,
    discovery::trusted_root,
    event::{
        AgentEvent, PermissionMode, PromptPart, ProposedEdit, ToolKind, ToolStatus, ToolSubject,
        TurnEnd,
    },
    process::{AgentProcess, SpawnError},
    session::{Command, Config},
};

use super::{
    confine,
    host::{self, Incoming, TurnHost},
    types::{
        self, Initialized, MessageContent, NewSession, PromptResult, SessionChange, SessionUpdate,
        Tool,
    },
};

type Events = mpsc::UnboundedSender<AgentEvent>;

pub(crate) fn start(
    mut config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    closing: oneshot::Receiver<bool>,
    events: Events,
) -> Result<JoinHandle<Option<ExitStatus>>, SpawnError> {
    config.root =
        trusted_root(&config.root, &config.trust_directory).ok_or(SpawnError::Untrusted)?;
    let connection = Connection::spawn(&config)?;
    let worker = Worker {
        config,
        commands,
        closing,
        events,
        request_id: 0,
    };
    Ok(tokio::spawn(worker.run(connection)))
}

struct Worker {
    config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    closing: oneshot::Receiver<bool>,
    events: Events,
    request_id: u64,
}

enum End {
    Close(bool),
    Restart {
        resume: Option<String>,
        interrupted_open: bool,
    },
}

enum PromptEnd {
    Finished,
    Disconnected,
    Close(bool),
    Restart,
}

impl Worker {
    async fn run(mut self, mut connection: Connection) -> Option<ExitStatus> {
        let mut prompt = None;
        loop {
            match self.run_connection(&mut connection, prompt.take()).await {
                End::Close(immediate) => {
                    return connection.close(immediate, Some(&self.events)).await;
                }
                End::Restart {
                    resume,
                    interrupted_open,
                } => {
                    let (status, footer) = if interrupted_open {
                        (connection.abort().await, TurnEnd::Cancelled)
                    } else {
                        (
                            connection.close(true, None).await,
                            TurnEnd::StoppedRestarted,
                        )
                    };
                    self.emit(AgentEvent::TurnEnd(footer));
                    self.config.resume = resume;
                    prompt = self.wait_for_prompt().await;
                    if prompt.is_none() {
                        return status;
                    }
                    match Connection::spawn(&self.config) {
                        Ok(next) => connection = next,
                        Err(_) => {
                            self.emit(
                                OpenError::Invalid("Could not restart the ACP agent.")
                                    .event(self.config.resume.is_some()),
                            );
                            return status;
                        }
                    }
                }
            }
        }
    }

    async fn wait_for_prompt(&mut self) -> Option<Vec<PromptPart>> {
        loop {
            futures::select_biased! {
                _ = (&mut self.closing).fuse() => return None,
                command = self.commands.recv().fuse() => match command {
                    Some(Command::Prompt(parts)) => return Some(parts),
                    None => return None,
                    _ => {}
                }
            }
        }
    }

    async fn run_connection(
        &mut self,
        connection: &mut Connection,
        prompt: Option<Vec<PromptPart>>,
    ) -> End {
        let mut prompts = VecDeque::from_iter(prompt);
        let opened = {
            let mut opening = pin!(
                timeout(
                    self.config.initialize_timeout,
                    connection.open(&self.config)
                )
                .fuse()
            );
            loop {
                futures::select_biased! {
                    immediate = (&mut self.closing).fuse() => return End::Close(immediate.unwrap_or(false)),
                    command = self.commands.recv().fuse() => match command {
                        Some(Command::Prompt(parts)) => prompts.push_back(parts),
                        Some(Command::Interrupt) => return End::Restart {
                            resume: self.config.resume.clone(),
                            interrupted_open: true,
                        },
                        Some(Command::Decide(..)) => {}
                        None => return End::Close(false),
                    },
                    ready = opening.as_mut() => break ready,
                }
            }
        };
        let open = match opened {
            Ok(Ok(open)) => open,
            failure => {
                let error = match failure {
                    Ok(Err(error)) => error,
                    _ => OpenError::Invalid("Timed out opening the ACP session."),
                };
                self.emit(error.event(self.config.resume.is_some()));
                return End::Close(false);
            }
        };
        self.emit(AgentEvent::SessionReady {
            session_id: open.id.clone(),
            can_load: open.can_load,
        });
        loop {
            let parts = if let Some(parts) = prompts.pop_front() {
                parts
            } else {
                futures::select_biased! {
                    immediate = (&mut self.closing).fuse() => return End::Close(immediate.unwrap_or(false)),
                    frame = connection.frames.recv().fuse() => {
                        if let Some(Incoming::Request(peer)) = frame {
                            futures::select_biased! {
                                immediate = (&mut self.closing).fuse() => return End::Close(immediate.unwrap_or(false)),
                                _ = peer.outside_turn(&self.config, Some(&open.id)).fuse() => {}
                            }
                        }
                        continue;
                    }
                    incoming = connection.incoming.recv().fuse() => {
                        if !matches!(incoming, Some(Event::Notification { .. })) {
                            return End::Close(false);
                        }
                        continue;
                    }
                    command = self.commands.recv().fuse() => match command {
                        Some(Command::Prompt(parts)) => parts,
                        None => return End::Close(false),
                        _ => continue,
                    }
                }
            };
            match self.prompt(connection, &open, parts).await {
                PromptEnd::Finished => {}
                PromptEnd::Disconnected => return End::Close(false),
                PromptEnd::Close(immediate) => return End::Close(immediate),
                PromptEnd::Restart => {
                    return End::Restart {
                        resume: open.can_load.then_some(open.id),
                        interrupted_open: false,
                    };
                }
            }
        }
    }

    async fn prompt(
        &mut self,
        connection: &mut Connection,
        open: &Open,
        parts: Vec<PromptPart>,
    ) -> PromptEnd {
        let router = connection.router.clone();
        let params = types::prompt(&self.config.root, &open.id, parts, open.embedded_context);
        let mut response = pin!(router.request("session/prompt", params).fuse());
        // Enqueue the prompt before a Stop that was already waiting in the command queue.
        if let Poll::Ready(result) = futures::poll!(response.as_mut()) {
            self.finish(result, false);
            return PromptEnd::Disconnected;
        }
        let mut turn = Turn::default();
        let mut stop = None;
        let mut queued = VecDeque::new();
        loop {
            let outcome = futures::select_biased! {
                immediate = (&mut self.closing).fuse() => PromptEnd::Close(immediate.unwrap_or(false)),
                _ = async {
                    match stop {
                        Some(deadline) => sleep_until(deadline).await,
                        None => futures::future::pending().await,
                    }
                }.fuse() => PromptEnd::Restart,
                command = next_command(&mut self.commands, &mut queued).fuse() => match command {
                    Some(Command::Interrupt) if stop.is_none() => {
                        let deadline = Instant::now() + self.config.stop_timeout;
                        stop = Some(deadline);
                        let cancel = router.notify("session/cancel", json!({"sessionId": open.id}));
                        let sent = futures::select_biased! {
                            immediate = (&mut self.closing).fuse() => {
                                turn.host.cancel(&self.events);
                                return PromptEnd::Close(immediate.unwrap_or(false));
                            }
                            sent = timeout_at(deadline, cancel).fuse() => sent,
                        };
                        turn.host.cancel(&self.events);
                        if sent.is_err() {
                            PromptEnd::Restart
                        } else {
                            continue;
                        }
                    }
                    Some(Command::Decide(id, decision)) if stop.is_none() => {
                        let decide = turn.host.decide(&id, decision, &self.config, &self.events);
                        if let Some(end) = serve(decide, &mut self.closing, &mut self.commands, &mut queued, &mut connection.incoming).await {
                            if matches!(end, PromptEnd::Disconnected) {
                                turn.host.cancel(&self.events);
                                self.finish(response.as_mut().await, false);
                            }
                            end
                        } else {
                            continue;
                        }
                    }
                    None => PromptEnd::Close(false),
                    _ => continue,
                },
                frame = connection.frames.recv().fuse() => {
                    match frame {
                        Some(Incoming::Request(peer)) => {
                            if stop.is_some() {
                                peer.cancel();
                            } else {
                                let request = turn.host.request(*peer, &open.id, &self.config, &mut self.request_id, &self.events);
                                if let Some(end) = serve(request, &mut self.closing, &mut self.commands, &mut queued, &mut connection.incoming).await {
                                    turn.host.cancel(&self.events);
                                    if matches!(end, PromptEnd::Disconnected) {
                                        self.finish(response.as_mut().await, false);
                                    }
                                    return end;
                                }
                            }
                        }
                        Some(Incoming::Update(params)) => {
                            if let Ok(update) = serde_json::from_value::<SessionUpdate>(params)
                                && update.session_id == open.id
                            {
                                turn.update(update.update, self);
                            }
                        }
                        None => {}
                    }
                    continue;
                },
                event = connection.incoming.recv().fuse() => match event {
                    Some(Event::Notification { .. }) => continue,
                    _ => {
                        turn.host.cancel(&self.events);
                        self.finish(response.as_mut().await, stop.is_some());
                        PromptEnd::Disconnected
                    }
                },
                result = response.as_mut() => {
                    turn.host.cancel(&self.events);
                    let disconnected = matches!(result, Err(Error::Closed | Error::Transport(_)));
                    self.finish(result, stop.is_some());
                    if disconnected { PromptEnd::Disconnected } else { PromptEnd::Finished }
                }
            };
            turn.host.cancel(&self.events);
            return outcome;
        }
    }

    fn finish(&self, result: Result<Value, Error>, stopped: bool) {
        let end = if stopped || matches!(&result, Err(Error::Remote(error)) if error.code == -32800)
        {
            TurnEnd::Cancelled
        } else {
            match result {
                Ok(value) => serde_json::from_value::<PromptResult>(value)
                    .map(|result| result.stop_reason.into())
                    .unwrap_or_else(|_| TurnEnd::Error("Invalid ACP prompt response.".into())),
                Err(Error::Closed | Error::Transport(_)) => {
                    TurnEnd::Error("The ACP agent exited during the turn.".into())
                }
                Err(_) => TurnEnd::Error("The ACP prompt failed.".into()),
            }
        };
        self.emit(AgentEvent::TurnEnd(end));
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event);
    }
}

async fn next_command(
    commands: &mut mpsc::UnboundedReceiver<Command>,
    queued: &mut VecDeque<Command>,
) -> Option<Command> {
    match queued.pop_front() {
        Some(command) => Some(command),
        None => commands.recv().await,
    }
}

// A host may need to wait for the editor thread. Keep shutdown and Stop live
// while waiting, and retain any other decisions for the normal turn loop.
async fn serve(
    operation: impl Future<Output = ()>,
    closing: &mut oneshot::Receiver<bool>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    queued: &mut VecDeque<Command>,
    incoming: &mut mpsc::UnboundedReceiver<Event>,
) -> Option<PromptEnd> {
    let mut operation = pin!(operation.fuse());
    loop {
        futures::select_biased! {
            immediate = (&mut *closing).fuse() => return Some(PromptEnd::Close(immediate.unwrap_or(false))),
            command = commands.recv().fuse() => match command {
                Some(Command::Interrupt) => {
                    queued.push_front(Command::Interrupt);
                    return None;
                }
                Some(decision @ Command::Decide(..)) => queued.push_back(decision),
                Some(Command::Prompt(_)) => {}
                None => return Some(PromptEnd::Close(false)),
            },
            event = incoming.recv().fuse() => {
                if !matches!(event, Some(Event::Notification { .. })) {
                    return Some(PromptEnd::Disconnected);
                }
            },
            _ = operation.as_mut() => return None,
        }
    }
}

struct Connection {
    process: AgentProcess,
    router: Router,
    incoming: mpsc::UnboundedReceiver<Event>,
    frames: mpsc::UnboundedReceiver<Incoming>,
}

struct Open {
    id: String,
    can_load: bool,
    embedded_context: bool,
}

enum OpenError {
    AuthRequired,
    Invalid(&'static str),
}

impl OpenError {
    fn event(self, resuming: bool) -> AgentEvent {
        let message = match self {
            Self::AuthRequired if !resuming => return AgentEvent::AuthRequired,
            Self::AuthRequired => "Sign in with the agent's own CLI, then start a new session.",
            Self::Invalid(message) => message,
        };
        if resuming {
            AgentEvent::ResumeFailed(message.into())
        } else {
            AgentEvent::ProtocolError(message.into())
        }
    }
}

impl From<Error> for OpenError {
    fn from(error: Error) -> Self {
        if matches!(error, Error::Remote(error) if error.code == -32000) {
            Self::AuthRequired
        } else {
            Self::Invalid("Could not open the ACP session.")
        }
    }
}

impl Connection {
    fn spawn(config: &Config) -> Result<Self, SpawnError> {
        let mut process = AgentProcess::spawn(
            &config.root,
            &config.trust_directory,
            &config.executable,
            config.acp_args.clone(),
            &config.path,
        )?;
        let (router, incoming) = Router::start_lines(
            process.stdout.take().expect("piped ACP stdout"),
            process.stdin.take().expect("piped ACP stdin"),
        );
        let frames = host::register(&router);
        Ok(Self {
            process,
            router,
            incoming,
            frames,
        })
    }

    async fn open(&mut self, config: &Config) -> Result<Open, OpenError> {
        let response = self
            .request_open("initialize", types::initialize(), config, None)
            .await?;
        let initialized: Initialized = serde_json::from_value(response)
            .map_err(|_| OpenError::Invalid("Invalid ACP initialize response."))?;
        if initialized.protocol_version != types::VERSION {
            return Err(OpenError::Invalid("Unsupported ACP version."));
        }
        let can_load = initialized.agent_capabilities.load_session;
        let mut params = json!({"cwd": config.root, "mcpServers": []});
        let id = if let Some(id) = &config.resume {
            if !can_load {
                return Err(OpenError::Invalid(
                    "This ACP agent cannot load saved sessions.",
                ));
            }
            params["sessionId"] = json!(id);
            self.request_open("session/load", params, config, Some(id))
                .await?;
            // Notifications sent during load replay are already in the router's queue.
            // The saved transcript is authoritative and the next prompt has not been sent.
            while let Ok(frame) = self.frames.try_recv() {
                if let Incoming::Request(peer) = frame {
                    peer.outside_turn(config, Some(id)).await;
                }
            }
            id.clone()
        } else {
            let response = self
                .request_open("session/new", params, config, None)
                .await?;
            let session: NewSession = serde_json::from_value(response)
                .map_err(|_| OpenError::Invalid("Invalid ACP session response."))?;
            session.session_id
        };
        Ok(Open {
            id,
            can_load,
            embedded_context: initialized
                .agent_capabilities
                .prompt_capabilities
                .embedded_context,
        })
    }

    async fn request_open(
        &mut self,
        method: &str,
        params: Value,
        config: &Config,
        session: Option<&str>,
    ) -> Result<Value, Error> {
        let mut response = pin!(self.router.request(method, params).fuse());
        loop {
            futures::select_biased! {
                response = response.as_mut() => return response,
                frame = self.frames.recv().fuse() => {
                    if let Some(Incoming::Request(peer)) = frame {
                        peer.outside_turn(config, session).await;
                    }
                }
            }
        }
    }

    async fn abort(mut self) -> Option<ExitStatus> {
        self.router.close();
        // An unopened connection cannot negotiate a turn cancellation.
        self.process.kill_now().await.ok()
    }

    async fn close(mut self, immediate: bool, events: Option<&Events>) -> Option<ExitStatus> {
        self.router.close();
        let status = if immediate {
            self.process.shutdown_now().await
        } else {
            self.process.shutdown().await
        }
        .ok();
        if let Some(events) = events {
            let _ = events.send(AgentEvent::Exited {
                status,
                stderr_tail: self.process.stderr_tail(),
            });
        }
        status
    }
}

#[derive(Default)]
struct Turn {
    text_break: bool,
    tools: HashMap<String, ToolState>,
    host: TurnHost,
}

impl Turn {
    fn update(&mut self, update: SessionChange, worker: &Worker) {
        match update {
            SessionChange::AgentMessageChunk {
                content: MessageContent::Text { text },
            } if !text.is_empty() => {
                if std::mem::take(&mut self.text_break) {
                    worker.emit(AgentEvent::TextBreak);
                }
                worker.emit(AgentEvent::TextDelta(text));
            }
            SessionChange::AgentThoughtChunk {
                content: MessageContent::Text { text },
            } => {
                worker.emit(AgentEvent::ThoughtDelta(text));
            }
            SessionChange::ToolCall(tool) => self.tool(tool, true, worker),
            SessionChange::ToolCallUpdate(tool) => self.tool(tool, false, worker),
            _ => {}
        }
    }

    fn tool(&mut self, tool: Tool, first: bool, worker: &Worker) {
        let root = &worker.config.root;
        let state = self.tools.entry(tool.tool_call_id.clone()).or_default();
        if let Some(kind) = tool.kind {
            state.kind = kind.into();
        }
        let previous = state.status;
        if let Some(status) = tool.status {
            state.status = status.into();
        }
        let path = tool.path();
        let detail = tool
            .content
            .as_deref()
            .and_then(types::tool_detail)
            .or_else(|| path.map(|path| display_path(root, path).display().to_string()));
        let proposed = tool
            .content
            .as_deref()
            .map(|content| types::proposed_edit(content, |path| display_path(root, path)));
        if state.kind == ToolKind::Edit
            && state.target.is_none()
            && let Some(path) = path
            && let Ok(canonical) = confine(root, path)
        {
            state.target = Some(canonical.clone());
            if state.status != ToolStatus::Completed {
                state.disk_edit = DiskEdit::capture(path, canonical);
            }
        }
        if first {
            self.text_break = true;
            let subject = match state.kind {
                ToolKind::Read | ToolKind::Edit => path
                    .and_then(|path| confine(root, &root.join(path)).ok())
                    .and_then(|path| path.strip_prefix(root).ok().map(Path::to_owned))
                    .map(ToolSubject::Path),
                ToolKind::Run => tool
                    .command()
                    .map(|command| ToolSubject::Command(command.into())),
                ToolKind::Other => None,
            };
            worker.emit(AgentEvent::ToolCall {
                id: tool.tool_call_id.clone(),
                kind: state.kind,
                title: tool.title.unwrap_or_else(|| "Tool".into()),
                subject,
                detail: detail.clone(),
                edit: proposed.clone().flatten(),
            });
        }
        if !first || state.status != ToolStatus::Pending {
            worker.emit(AgentEvent::ToolUpdate {
                id: tool.tool_call_id.clone(),
                status: state.status,
                detail,
                edit: proposed,
            });
        }
        if state.kind == ToolKind::Edit
            && state.status == ToolStatus::Completed
            && (first || previous != ToolStatus::Completed)
        {
            let diff = state
                .disk_edit
                .take()
                .and_then(|snapshot| snapshot.finish(root));
            let ask = worker.config.permission_mode == PermissionMode::Ask;
            if !self
                .host
                .saw_approval(&tool.tool_call_id, state.target.as_deref(), ask)
            {
                worker.emit(AgentEvent::AppliedEdit {
                    id: tool.tool_call_id,
                    title: if ask {
                        "Applied without asking (allowed by the agent's own settings)"
                    } else {
                        "Applied edit"
                    }
                    .into(),
                    edit: diff,
                });
            }
        }
    }
}

struct ToolState {
    kind: ToolKind,
    status: ToolStatus,
    target: Option<PathBuf>,
    disk_edit: Option<DiskEdit>,
}

impl Default for ToolState {
    fn default() -> Self {
        Self {
            kind: ToolKind::Other,
            status: ToolStatus::Pending,
            target: None,
            disk_edit: None,
        }
    }
}

struct DiskEdit {
    original: PathBuf,
    canonical: PathBuf,
    before: Option<String>,
}

impl DiskEdit {
    fn capture(path: &Path, canonical: PathBuf) -> Option<Self> {
        let before = file_text(&canonical).ok()?;
        Some(Self {
            original: path.into(),
            canonical,
            before,
        })
    }

    fn finish(self, root: &Path) -> Option<ProposedEdit> {
        if confine(root, &self.original).ok()? != self.canonical {
            return None;
        }
        let after = file_text(&self.canonical).ok()?;
        (self.before != after).then(|| ProposedEdit {
            path: display_path(root, &self.canonical),
            old_text: self.before,
            new_text: after.unwrap_or_default(),
        })
    }
}

fn display_path(root: &Path, path: &Path) -> PathBuf {
    confine(root, path).map_or_else(
        |_| path.to_owned(),
        |canonical| {
            canonical
                .strip_prefix(root)
                .unwrap_or(&canonical)
                .to_owned()
        },
    )
}
