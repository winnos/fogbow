//! Claude Code subprocess session.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    pin::pin,
    process::ExitStatus,
    time::Duration,
};

use futures::future::{Either, select};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::pipe::{Receiver, Sender},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

use crate::{
    acp::confine_project_read,
    discovery::trusted_root,
    event::{
        AgentEvent, Decision, PermissionMode, PromptPart, ProposedEdit, ToolKind, ToolStatus,
        ToolSubject, TurnEnd,
    },
    ndjson::{LineSplitter, Record},
    process::{AgentProcess, SpawnError},
    session::{Command, Config},
};

use super::{
    edit::{self, Base, file_text, project_path, relative_path, tool_path},
    launch_args,
    wire::{self, Decoder, Message, Permission, ToolCall},
};

type Events = mpsc::UnboundedSender<AgentEvent>;
const INITIALIZE_ID: &str = "tempest-initialize";
const INTERRUPT_ID: &str = "tempest-interrupt";
const OUTSIDE: &str = "outside this project";
const STALE_EDIT: &str =
    "Edit preview is stale or unavailable. Read the file again before proposing an edit.";
const APPLIED_WITHOUT_ASKING: &str = "Applied without asking (allowed by the agent's own settings)";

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
        permission_revision: 0,
    };
    Ok(tokio::spawn(worker.run(connection)))
}

struct Worker {
    config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    closing: oneshot::Receiver<bool>,
    events: Events,
    permission_revision: u64,
}

enum End {
    Close(bool),
    Restart(Option<String>),
}

impl Worker {
    async fn run(mut self, mut connection: Connection) -> Option<ExitStatus> {
        let mut prompt = None;
        loop {
            match self.run_connection(&mut connection, prompt.take()).await {
                End::Close(immediate) => {
                    return connection.close(immediate, Some(&self.events)).await;
                }
                End::Restart(resume) => {
                    let status = connection.close(true, None).await;
                    self.emit(AgentEvent::TurnEnd(TurnEnd::StoppedRestarted));
                    self.config.resume = resume.or(self.config.resume.take());
                    prompt = self.wait_for_prompt().await;
                    if prompt.is_none() {
                        return status;
                    }
                    match Connection::spawn(&self.config) {
                        Ok(next) => connection = next,
                        Err(_) => {
                            report_start_failure(
                                &self.events,
                                self.config.resume.is_some(),
                                wire::error_with_hint("Could not restart Claude Code."),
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
            match select(&mut self.closing, pin!(self.commands.recv())).await {
                Either::Right((Some(Command::Prompt(parts)), _)) => return Some(parts),
                Either::Left(_) | Either::Right((None, _)) => return None,
                _ => {}
            }
        }
    }

    async fn run_connection(
        &mut self,
        connection: &mut Connection,
        mut prompt: Option<Vec<PromptPart>>,
    ) -> End {
        let mut session_id = match self.initialize(connection, &mut prompt).await {
            Ok(id) => id,
            Err(end) => return end,
        };
        let mut turn = Turn::default();
        loop {
            let activity = if let Some(parts) = prompt.take() {
                Activity::Command(Some(Command::Prompt(parts)))
            } else if let Some(deadline) = turn.stopping {
                if Instant::now() >= deadline {
                    turn.cancel_permissions(&self.events);
                    return End::Restart(session_id);
                }
                match timeout_at(deadline, self.activity(&mut connection.output)).await {
                    Ok(activity) => activity,
                    Err(_) => {
                        turn.cancel_permissions(&self.events);
                        return End::Restart(session_id);
                    }
                }
            } else {
                self.activity(&mut connection.output).await
            };
            let resuming = self.config.resume.is_some() && session_id.is_none();
            let sent = match activity {
                Activity::Close(immediate) => {
                    turn.cancel_permissions(&self.events);
                    return End::Close(immediate);
                }
                Activity::Command(None) => return End::Close(false),
                Activity::Command(Some(Command::Prompt(parts))) if !turn.active => {
                    turn.active = true;
                    let id = session_id.as_deref().or(self.config.resume.as_deref());
                    connection.send(wire::user_turn(id, parts)).await
                }
                Activity::Command(Some(Command::Interrupt))
                    if turn.active && turn.stopping.is_none() =>
                {
                    let deadline = Instant::now() + self.config.stop_timeout;
                    turn.stopping = Some(deadline);
                    let interrupt = turn.interrupt(connection, &self.events);
                    match timeout_at(deadline, interrupt).await {
                        Ok(result) => result,
                        Err(_) => {
                            turn.cancel_permissions(&self.events);
                            return End::Restart(session_id);
                        }
                    }
                }
                Activity::Command(Some(Command::Decide(id, decision))) => {
                    turn.decide(connection, id, decision, self).await
                }
                Activity::Command(_) => Ok(()),
                Activity::Message(Ok(Some(message))) => match message {
                    Message::Event(AgentEvent::SessionReady {
                        session_id: id,
                        can_load,
                    }) => {
                        self.emit(AgentEvent::SessionReady {
                            session_id: id.clone(),
                            can_load,
                        });
                        session_id = Some(id);
                        Ok(())
                    }
                    Message::Event(AgentEvent::TurnEnd(end)) => {
                        let end = if turn.stopping.is_some() {
                            TurnEnd::Cancelled
                        } else {
                            end
                        };
                        turn.cancel_permissions(&self.events);
                        turn = Turn::default();
                        let resume_failed = if resuming && let TurnEnd::Error(reason) = &end {
                            self.emit(AgentEvent::ResumeFailed(reason.clone()));
                            true
                        } else {
                            false
                        };
                        self.emit(AgentEvent::TurnEnd(end));
                        if resume_failed {
                            return End::Close(true);
                        }
                        Ok(())
                    }
                    Message::Event(AgentEvent::PermissionCancelled { request_id }) => {
                        turn.cancel_permission(&request_id, &self.events);
                        Ok(())
                    }
                    Message::Event(event) => {
                        if let AgentEvent::ToolUpdate { id, status, .. } = &event {
                            let applied = turn.edit_completed(id, *status, &self.config);
                            let changed = turn
                                .approved_edits
                                .remove(id)
                                .filter(|_| *status == ToolStatus::Completed);
                            self.emit(event);
                            if let Some(path) = changed {
                                self.emit(AgentEvent::FileChanged(path));
                            }
                            if let Some(applied) = applied {
                                self.emit(applied);
                            }
                        } else {
                            self.emit(event);
                        }
                        Ok(())
                    }
                    Message::Tool(tool) => {
                        self.emit(turn.tool_call(tool, &self.config.root));
                        Ok(())
                    }
                    Message::Permission(request) => {
                        let deadline = turn.stopping;
                        let permission =
                            turn.permission(connection, request, &self.config, &self.events);
                        if let Some(deadline) = deadline {
                            match timeout_at(deadline, permission).await {
                                Ok(result) => result,
                                Err(_) => return End::Restart(session_id),
                            }
                        } else {
                            permission.await
                        }
                    }
                    Message::ControlResponse { .. } => Ok(()),
                },
                Activity::Message(_) => {
                    turn.cancel_permissions(&self.events);
                    self.report_exit(&turn, resuming);
                    return End::Close(false);
                }
            };
            if sent.is_err() {
                turn.cancel_permissions(&self.events);
                self.report_exit(&turn, resuming);
                return End::Close(true);
            }
        }
    }

    async fn initialize(
        &mut self,
        connection: &mut Connection,
        prompt: &mut Option<Vec<PromptPart>>,
    ) -> Result<Option<String>, End> {
        let handshake = pin!(timeout(
            self.config.initialize_timeout,
            connection.initialize()
        ));
        let mut handshake = handshake;
        loop {
            let command = async {
                match select(&mut self.closing, pin!(self.commands.recv())).await {
                    Either::Left((closed, _)) => Activity::Close(closed.unwrap_or(false)),
                    Either::Right((command, _)) => Activity::Command(command),
                }
            };
            match select(pin!(command), &mut handshake).await {
                Either::Left((Activity::Close(immediate), _)) => return Err(End::Close(immediate)),
                Either::Left((Activity::Command(None), _)) => return Err(End::Close(false)),
                Either::Left((Activity::Command(Some(Command::Prompt(parts))), _)) => {
                    if prompt.is_none() {
                        *prompt = Some(parts);
                    }
                }
                Either::Left((Activity::Command(Some(Command::Interrupt)), _))
                    if prompt.is_some() =>
                {
                    return Err(End::Restart(None));
                }
                Either::Left(_) => {}
                Either::Right((Ok(Ok(ready)), _)) => {
                    return Ok(ready.and_then(|event| {
                        let AgentEvent::SessionReady { session_id, .. } = &event else {
                            return None;
                        };
                        let id = session_id.clone();
                        let _ = self.events.send(event);
                        Some(id)
                    }));
                }
                Either::Right((result, _)) => {
                    let reason = match result {
                        Ok(Err(reason)) => reason,
                        Err(_) => {
                            wire::error_with_hint("Claude Code did not finish initialization.")
                        }
                        Ok(Ok(_)) => unreachable!(),
                    };
                    report_start_failure(&self.events, self.config.resume.is_some(), reason);
                    return Err(End::Close(true));
                }
            }
        }
    }

    async fn activity(&mut self, output: &mut Output) -> Activity {
        let command_or_message = async {
            match select(pin!(self.commands.recv()), pin!(output.next())).await {
                Either::Left((command, _)) => Activity::Command(command),
                Either::Right((message, _)) => Activity::Message(message),
            }
        };
        match select(&mut self.closing, pin!(command_or_message)).await {
            Either::Left((closed, _)) => Activity::Close(closed.unwrap_or(false)),
            Either::Right((activity, _)) => activity,
        }
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event);
    }

    fn report_exit(&self, turn: &Turn, resuming: bool) {
        if turn.stopping.is_some() {
            self.emit(AgentEvent::TurnEnd(TurnEnd::Cancelled));
            return;
        }
        let reason = wire::error_with_hint("Claude Code exited before finishing.");
        if resuming {
            self.emit(AgentEvent::ResumeFailed(reason.clone()));
        }
        if turn.active {
            self.emit(AgentEvent::TurnEnd(TurnEnd::Error(reason)));
        }
    }
}

enum Activity {
    Close(bool),
    Command(Option<Command>),
    Message(io::Result<Option<Message>>),
}

fn report_start_failure(events: &Events, resuming: bool, reason: String) {
    if resuming {
        let _ = events.send(AgentEvent::ResumeFailed(reason.clone()));
    }
    let _ = events.send(AgentEvent::ProtocolError(reason));
}

#[derive(Default)]
struct Turn {
    active: bool,
    stopping: Option<Instant>,
    pending: BTreeMap<String, PendingPermission>,
    edits: HashMap<String, Option<DiskEdit>>,
    asked: HashSet<String>,
    approved_edits: HashMap<String, PathBuf>,
}

struct PendingPermission {
    request: Permission,
    base: Option<Base>,
}

impl PendingPermission {
    fn refusal(&self) -> Option<Decision> {
        match self.base {
            Some(Base::Outside) => Some(deny("The file is outside this project.")),
            Some(Base::Unavailable) => Some(deny(STALE_EDIT)),
            _ => None,
        }
    }

    fn current(request: &Permission, root: &Path) -> Option<(Base, Option<String>)> {
        (wire::tool_kind(&request.name) == ToolKind::Edit).then(|| {
            match tool_path(&request.name, &request.input).filter(|path| path.is_absolute()) {
                Some(path) if edit::supports(&request.name) => Base::current(root, path),
                Some(path) if project_path(root, path).is_none() => (Base::Outside, None),
                None => (Base::Unavailable, None),
                _ => (Base::Unavailable, None),
            }
        })
    }

    fn offer(
        request: Permission,
        host_id: &str,
        root: &Path,
        current: Option<(Base, Option<String>)>,
    ) -> (Self, AgentEvent) {
        let mut event = request.event();
        let AgentEvent::PermissionRequest {
            request_id,
            detail,
            edit,
            ..
        } = &mut event
        else {
            unreachable!("Claude permission event")
        };
        *request_id = host_id.into();
        let base = current.map(|(base, text)| match &base {
            Base::File { canonical, .. } => {
                let relative = relative_path(root, canonical);
                *detail = Some(relative.display().to_string());
                match edit::propose(&request.name, &request.input, text.as_deref()) {
                    Ok(Some(mut preview)) => {
                        preview.path = relative;
                        *edit = Some(preview);
                        base
                    }
                    _ => {
                        *detail = Some(format!("{} — {STALE_EDIT}", relative.display()));
                        Base::Unavailable
                    }
                }
            }
            Base::Outside => base,
            Base::Unavailable => {
                *detail = Some(STALE_EDIT.into());
                base
            }
        });
        if let Some(path) = tool_path(&request.name, &request.input) {
            match base {
                Some(Base::Outside) => {
                    *detail = Some(format!("{} ({OUTSIDE})", path.display()));
                }
                None => {
                    *detail = Some(match confine_project_read(root, path) {
                        Ok(canonical) if canonical == root => ".".into(),
                        Ok(canonical) => relative_path(root, &canonical).display().to_string(),
                        Err(_) => format!("{} ({OUTSIDE})", root.join(path).display()),
                    });
                }
                _ => {}
            }
        }
        (Self { request, base }, event)
    }
}

struct DiskEdit {
    original_path: PathBuf,
    canonical_path: PathBuf,
    before: Option<String>,
}

impl Turn {
    async fn permission(
        &mut self,
        connection: &mut Connection,
        request: Permission,
        config: &Config,
        events: &Events,
    ) -> io::Result<()> {
        if let Some(id) = &request.tool_use_id {
            self.asked.insert(id.clone());
        }
        let path = tool_path(&request.name, &request.input);
        let reads_path = edit::reads_path(&request.name);
        let outside = path.is_some_and(|path| {
            if reads_path {
                confine_project_read(&config.root, path).is_err()
            } else {
                project_path(&config.root, path).is_none()
            }
        });
        let decision = if self.stopping.is_some() {
            stop_decision()
        } else if request.name == "AskUserQuestion" {
            deny("Ask in the chat instead.")
        } else if config.permission_mode == PermissionMode::FullAccess && !(outside && reads_path) {
            if outside || (edit::supports(&request.name) && path.is_none()) {
                deny("File is outside this project or has no usable path.")
            } else {
                Decision::Allow
            }
        } else {
            let id = request.request_id.clone();
            let current = PendingPermission::current(&request, &config.root);
            let (pending, event) = PendingPermission::offer(request, &id, &config.root, current);
            let _ = events.send(event);
            if let Some(decision) = pending.refusal() {
                connection
                    .answer(pending.request, decision.clone(), false)
                    .await?;
                let _ = events.send(AgentEvent::EditDecision {
                    request_id: id,
                    decision,
                });
                return Ok(());
            }
            self.pending.insert(id, pending);
            return Ok(());
        };
        connection
            .answer(request, decision, self.stopping.is_some())
            .await
    }

    async fn decide(
        &mut self,
        connection: &mut Connection,
        id: String,
        decision: Decision,
        worker: &mut Worker,
    ) -> io::Result<()> {
        let Some(pending) = self.pending.remove(&id) else {
            return Ok(());
        };
        if decision == Decision::Allow && pending.base.is_some() {
            let root = &worker.config.root;
            let current = PendingPermission::current(&pending.request, root);
            let current_base = current.as_ref().map(|(base, _)| base);
            if current_base != pending.base.as_ref() {
                worker.permission_revision += 1;
                let new_id = format!(
                    "{}:refresh:{}",
                    pending.request.request_id, worker.permission_revision
                );
                let (pending, event) =
                    PendingPermission::offer(pending.request, &new_id, root, current);
                if let Some(decision) = pending.refusal() {
                    connection
                        .answer(pending.request, decision.clone(), false)
                        .await?;
                    worker.emit(AgentEvent::EditDecision {
                        request_id: id,
                        decision,
                    });
                    return Ok(());
                }
                // The old card's queued decisions cannot approve the revised diff.
                worker.emit(AgentEvent::PermissionCancelled { request_id: id });
                self.pending.insert(new_id, pending);
                worker.emit(event);
                return Ok(());
            }
        }
        if let Some(Base::File { canonical, .. }) = &pending.base
            && decision == Decision::Allow
            && let Some(tool_id) = &pending.request.tool_use_id
        {
            self.approved_edits
                .insert(tool_id.clone(), canonical.clone());
        }
        connection
            .answer(pending.request, decision.clone(), false)
            .await?;
        if pending.base.is_some() {
            worker.emit(AgentEvent::EditDecision {
                request_id: id,
                decision,
            });
        }
        Ok(())
    }

    async fn interrupt(&mut self, connection: &mut Connection, events: &Events) -> io::Result<()> {
        let pending = std::mem::take(&mut self.pending);
        for id in pending.keys() {
            let _ = events.send(AgentEvent::PermissionCancelled {
                request_id: id.clone(),
            });
        }
        for pending in pending.into_values() {
            connection
                .answer(pending.request, stop_decision(), true)
                .await?;
        }
        connection.send(wire::interrupt(INTERRUPT_ID)).await
    }

    fn cancel_permissions(&mut self, events: &Events) {
        for (request_id, _) in std::mem::take(&mut self.pending) {
            let _ = events.send(AgentEvent::PermissionCancelled { request_id });
        }
    }

    fn cancel_permission(&mut self, wire_id: &str, events: &Events) {
        let host_id = self.pending.iter().find_map(|(host_id, pending)| {
            (pending.request.request_id == wire_id).then(|| host_id.clone())
        });
        if let Some(request_id) = host_id {
            self.pending.remove(&request_id);
            let _ = events.send(AgentEvent::PermissionCancelled { request_id });
        }
    }

    fn tool_call(&mut self, tool: ToolCall, root: &Path) -> AgentEvent {
        let mut event = tool.event();
        if let AgentEvent::ToolCall {
            subject, detail, ..
        } = &mut event
            && let Some(ToolSubject::Path(path)) = subject
        {
            let relative =
                project_path(root, &root.join(path)).map(|path| relative_path(root, &path));
            *detail = relative.as_ref().map(|path| path.display().to_string());
            *subject = relative.map(ToolSubject::Path);
        }
        if let AgentEvent::ToolCall {
            kind: ToolKind::Edit,
            detail,
            ..
        } = &mut event
        {
            let snapshot = tool_path(&tool.name, &tool.input).and_then(|path| {
                let canonical_path = project_path(root, path)?;
                *detail = Some(relative_path(root, &canonical_path).display().to_string());
                let before = file_text(&canonical_path).ok()?;
                Some(DiskEdit {
                    original_path: path.into(),
                    canonical_path,
                    before,
                })
            });
            self.edits.insert(tool.id, snapshot);
        }
        event
    }

    fn edit_completed(
        &mut self,
        id: &str,
        status: ToolStatus,
        config: &Config,
    ) -> Option<AgentEvent> {
        let snapped = self.edits.remove(id)?;
        let asked = self.asked.remove(id);
        if status != ToolStatus::Completed
            || (asked && config.permission_mode == PermissionMode::Ask)
        {
            return None;
        }
        let edit = snapped.and_then(|snapshot| {
            if project_path(&config.root, &snapshot.original_path)? != snapshot.canonical_path {
                return None;
            }
            let after = file_text(&snapshot.canonical_path).ok()??;
            if snapshot.before.as_deref() == Some(after.as_str()) {
                return None;
            }
            Some(ProposedEdit {
                path: relative_path(&config.root, &snapshot.canonical_path),
                old_text: snapshot.before,
                new_text: after,
            })
        });
        let title = if config.permission_mode == PermissionMode::Ask {
            APPLIED_WITHOUT_ASKING
        } else {
            "Applied edit"
        };
        Some(AgentEvent::AppliedEdit {
            id: id.into(),
            title: title.into(),
            edit,
        })
    }
}

fn stop_decision() -> Decision {
    deny("Turn stopped.")
}

fn deny(message: &str) -> Decision {
    Decision::Deny {
        message: message.into(),
    }
}

struct Connection {
    process: AgentProcess,
    stdin: Option<Sender>,
    write_timeout: Duration,
    output: Output,
}

impl Connection {
    fn spawn(config: &Config) -> Result<Self, SpawnError> {
        let mut process = AgentProcess::spawn(
            &config.root,
            &config.trust_directory,
            &config.executable,
            launch_args(config.permission_mode, config.resume.as_deref()),
            &config.path,
        )?;
        let stdin = process.stdin.take();
        let stdout = process.stdout.take().expect("piped agent stdout");
        Ok(Self {
            process,
            stdin,
            write_timeout: config.stop_timeout,
            output: Output {
                stdout,
                splitter: LineSplitter::default(),
                decoder: Decoder::default(),
                pending: VecDeque::new(),
            },
        })
    }

    async fn answer(
        &mut self,
        request: Permission,
        decision: Decision,
        interrupt: bool,
    ) -> io::Result<()> {
        self.send(wire::permission_response(
            &request.request_id,
            request.input,
            decision,
            interrupt,
        ))
        .await
    }

    async fn send(&mut self, message: Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        let stdin = self.stdin.as_mut().expect("piped agent stdin");
        timeout(self.write_timeout, stdin.write_all(&bytes)).await?
    }

    async fn initialize(&mut self) -> Result<Option<AgentEvent>, String> {
        self.send(wire::initialize(INITIALIZE_ID))
            .await
            .map_err(|_| wire::error_with_hint("Could not initialize Claude Code."))?;
        let mut ready = None;
        loop {
            match self.output.next().await {
                Ok(Some(Message::ControlResponse {
                    request_id,
                    success,
                })) if request_id == INITIALIZE_ID => {
                    return if success {
                        Ok(ready)
                    } else {
                        Err(wire::error_with_hint(
                            "Claude Code rejected initialization.",
                        ))
                    };
                }
                Ok(Some(Message::Event(event @ AgentEvent::SessionReady { .. }))) => {
                    ready = Some(event)
                }
                Ok(Some(Message::Event(AgentEvent::TurnEnd(TurnEnd::Error(reason))))) => {
                    return Err(reason);
                }
                Ok(Some(_)) => {}
                _ => {
                    return Err(wire::error_with_hint(
                        "Claude Code exited during initialization.",
                    ));
                }
            }
        }
    }

    async fn close(&mut self, immediate: bool, events: Option<&Events>) -> Option<ExitStatus> {
        self.stdin.take();
        let status = if immediate {
            self.process.shutdown_now().await.ok()
        } else {
            self.process.shutdown().await.ok()
        };
        if let Some(events) = events {
            let _ = events.send(AgentEvent::Exited {
                status,
                stderr_tail: self.process.stderr_tail(),
            });
        }
        status
    }
}

struct Output {
    stdout: Receiver,
    splitter: LineSplitter,
    decoder: Decoder,
    pending: VecDeque<Message>,
}

impl Output {
    async fn next(&mut self) -> io::Result<Option<Message>> {
        let mut buffer = [0; 8192];
        loop {
            if let Some(message) = self.pending.pop_front() {
                return Ok(Some(message));
            }
            let count = self.stdout.read(&mut buffer).await?;
            let decode = |record| {
                if let Record::Json(line) = record {
                    self.decoder
                        .decode(&line, |message| self.pending.push_back(message));
                }
            };
            if count == 0 {
                std::mem::take(&mut self.splitter)
                    .finish()
                    .into_iter()
                    .for_each(decode);
                return Ok(self.pending.pop_front());
            }
            self.splitter.push(&buffer[..count], decode);
        }
    }
}
