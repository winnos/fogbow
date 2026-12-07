//! Keep the agent's runtime and event stream alive independently of the dock.

use std::{io, path::Path, thread};

use futures::{FutureExt, future::BoxFuture};
use gpui::{AppContext, Context, Task, Window};
use tempest_agent::{
    event::{AgentEvent, Decision, PromptPart, ToolKind, TurnEnd},
    session::{self, Config},
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    foundation::Foundation,
    state::agent_chat::{
        attachments::{self, Attachment, Chip, Source},
        transcript::{CardStatus, Content, RequestStatus, Status},
    },
};

pub(crate) struct Runtime {
    commands: mpsc::UnboundedSender<Command>,
    shutdown: oneshot::Sender<bool>,
    exit: BoxFuture<'static, ()>,
}

enum Command {
    Prompt(Vec<PromptPart>),
    Interrupt,
    Decide(String, Decision),
}

impl Runtime {
    fn start(config: Config, events: mpsc::UnboundedSender<AgentEvent>) -> io::Result<Self> {
        let (commands, mut pending) = mpsc::unbounded_channel();
        let (shutdown, mut closing) = oneshot::channel();
        let (exited, exit) = oneshot::channel::<()>();
        thread::Builder::new()
            .name("agent-chat".into())
            .spawn(move || {
                // Resolve the exit future on every path, even if startup has not run yet.
                let _exited = exited;
                if !matches!(closing.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                    return;
                }
                let resuming = config.resume.is_some();
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let report_start_failure = |error: String| {
                    let event = if resuming {
                        AgentEvent::ResumeFailed(error)
                    } else {
                        AgentEvent::ProtocolError(error)
                    };
                    let _ = events.send(event);
                };
                let runtime = match runtime {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        report_start_failure(error.to_string());
                        return;
                    }
                };
                runtime.block_on(async {
                    let (session, mut updates) = match session::start(config) {
                        Ok(started) => started,
                        Err(error) => {
                            report_start_failure(error.to_string());
                            return;
                        }
                    };
                    let immediate = loop {
                        futures::select_biased! {
                            close = (&mut closing).fuse() => break close.unwrap_or(true),
                            command = pending.recv().fuse() => match command {
                                Some(Command::Prompt(parts)) => {
                                    if !session.prompt(parts) {
                                        let _ = events.send(send_failed());
                                    }
                                }
                                Some(Command::Interrupt) => { session.interrupt(); }
                                Some(Command::Decide(id, decision)) => { session.decide(id, decision); }
                                None => break true,
                            },
                            update = updates.recv().fuse() => match update {
                                Some(update) => { let _ = events.send(update); }
                                None => break true,
                            }
                        }
                    };
                    if immediate {
                        session.shutdown_now().await;
                    } else {
                        session.shutdown().await;
                    }
                });
            })?;
        Ok(Self {
            commands,
            shutdown,
            exit: async move {
                let _ = exit.await;
            }
            .boxed(),
        })
    }

    fn prompt(&self, parts: Vec<PromptPart>) -> bool {
        self.commands.send(Command::Prompt(parts)).is_ok()
    }

    fn interrupt(&self) {
        let _ = self.commands.send(Command::Interrupt);
    }

    pub(crate) fn shutdown(self, immediate: bool) -> BoxFuture<'static, ()> {
        let _ = self.shutdown.send(immediate);
        self.exit
    }
}

fn send_failed() -> AgentEvent {
    AgentEvent::TurnEnd(TurnEnd::Error(
        "Could not send the prompt to the agent.".into(),
    ))
}

impl Foundation {
    pub(crate) fn agent_chat_edit_dirty(&self, relative: &Path) -> bool {
        let Some(root) = &self.canonical_file_operation_root else {
            return true;
        };
        let path = root.join(relative);
        self.documents.tabs.iter().any(|doc| {
            doc.matches_file_path(&path)
                && (doc.dirty
                    || (self
                        .documents
                        .active()
                        .is_some_and(|active| active.id == doc.id)
                        && self.composition().is_some()))
        })
    }

    pub(crate) fn decide_agent_chat_request(
        &mut self,
        id: &str,
        row: usize,
        decision: Decision,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.agent_chat.chat(id) else {
            return;
        };
        if chat.stopping {
            return;
        }
        let model = &chat.conversation.session;
        let Some(item) = row
            .checked_sub(model.dropped())
            .and_then(|index| model.items().get(index))
        else {
            return;
        };
        let (
            Content::Card {
                status: CardStatus::Request(RequestStatus::Pending),
                ..
            },
            Some(request),
        ) = (&item.content, &item.request_id)
        else {
            return;
        };
        let edit = matches!(
            item.content,
            Content::Card {
                kind: ToolKind::Edit,
                ..
            }
        ) || item.edit.is_some();
        if edit
            && decision == Decision::Allow
            && (item.edit.is_none()
                || item
                    .edits()
                    .any(|edit| self.agent_chat_edit_dirty(&edit.path)))
        {
            return;
        }
        if !chat.session.as_ref().is_some_and(|runtime| {
            runtime
                .commands
                .send(Command::Decide(request.clone(), decision.clone()))
                .is_ok()
        }) {
            return;
        }
        let request = request.clone();
        if edit {
            return;
        }
        let chat = self.agent_chat.chat_mut(id).unwrap();
        let model = &mut chat.conversation.session;
        if let Some(index) = model.decide(&request, &decision) {
            chat.dirty = true;
            chat.conversation.rows.remeasure_items(index..index + 1);
            cx.notify();
        }
    }

    pub(crate) fn send_agent_chat_prompt(&mut self, window: &Window, cx: &mut Context<Self>) {
        let panel = &self.agent_chat;
        if !self.can_launch_agent_chat()
            || panel.active.needs_continue()
            || panel.composer.attachment_task.is_some()
            || matches!(
                panel.active.conversation.session.status,
                Status::Working | Status::ReadOnly
            )
        {
            return;
        }
        let text = panel.composer.input.text();
        if text.trim().is_empty() {
            return;
        }
        let snapshot = |path: &Path, buffer: Option<&tempest_text::Buffer>| {
            (path.to_owned(), buffer.map(tempest_text::Buffer::snapshot))
        };
        let current = (!panel.composer.omit_current_file)
            .then(|| self.agent_chat_current_file())
            .flatten()
            .map(|(path, buffer)| snapshot(path, buffer));
        let mentioned = panel.composer.mentioned_files.iter().map(|path| {
            let buffer = self
                .canonical_file_operation_root
                .as_ref()
                .and_then(|root| {
                    let absolute = root.join(path);
                    self.documents
                        .tabs
                        .iter()
                        .find(|doc| {
                            doc.dirty && doc.view.is_none() && doc.matches_file_path(&absolute)
                        })
                        .and_then(|doc| doc.buffer.as_ref())
                });
            snapshot(path, buffer)
        });
        let files: Vec<_> = current.into_iter().chain(mentioned).collect();
        let selection = panel.composer.selection.clone();
        if (!files.is_empty() || selection.is_some())
            && let Some(root) = self.project_root.clone()
        {
            let scope = root.clone();
            let resolve = cx.background_spawn(async move {
                let files: Vec<_> = files
                    .into_iter()
                    .map(|(path, buffer)| (path, buffer.map(|buffer| buffer.serialize())))
                    .collect();
                attachments::resolve(
                    &root,
                    files
                        .iter()
                        .map(|(path, dirty)| Chip {
                            path,
                            source: dirty.as_deref().map_or(Source::Reference, Source::Dirty),
                        })
                        .chain(selection.iter().map(|selection| Chip {
                            path: &selection.path,
                            source: Source::Selection {
                                lines: selection.lines.clone(),
                                text: &selection.text,
                            },
                        })),
                )
            });
            self.agent_chat.composer.attachment_task =
                Some(cx.spawn_in(window, async move |view, cx| {
                    let result = resolve.await;
                    let _ = cx.update(|window, app| {
                        let _ = view.update(app, |view, cx| {
                            let composer = &mut view.agent_chat.composer;
                            composer.attachment_task = None;
                            if view.project_root.as_ref() != Some(&scope)
                                || composer.input.text() != text
                                || composer.input.composition().is_some()
                            {
                                return;
                            }
                            match result {
                                Ok(attachments) => {
                                    view.dispatch_agent_chat_prompt(text, attachments, window, cx)
                                }
                                Err(_) => {
                                    composer.attachment_error =
                                        Some("Could not attach the selected files.");
                                    cx.notify();
                                }
                            }
                        });
                    });
                }));
            return;
        }
        self.dispatch_agent_chat_prompt(text, Vec::new(), window, cx);
    }

    fn dispatch_agent_chat_prompt(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_launch_agent_chat() || self.agent_chat.active.needs_continue() {
            return;
        }
        let config = if self.agent_chat.active.session.is_none() {
            let Some(config) = self.agent_launch_config() else {
                return;
            };
            Some(config)
        } else {
            None
        };
        let panel = &mut self.agent_chat;
        let mut labels = Vec::new();
        let mut parts = vec![PromptPart::Text(text.clone())];
        for attachment in attachments {
            labels.push(match attachment.notice() {
                Some(notice) => format!("{} ({notice})", attachment.label),
                None => attachment.label,
            });
            parts.push(attachment.part);
        }
        if !panel.active.conversation.begin_turn(text, labels) {
            return;
        }
        if let Some((agent, _)) = &config {
            panel.active.conversation.session.agent = *agent;
        }
        panel.composer.clear();
        self.remember_active_agent_chat();
        if let Some((_, config)) = config {
            self.launch_agent_chat(config, window, cx);
        }
        if !self
            .agent_chat
            .active
            .session
            .as_ref()
            .is_some_and(|session| session.prompt(parts))
            && self.agent_chat.active.conversation.session.status == Status::Working
        {
            let id = self.agent_chat.active.id.clone();
            self.reap_agent_chat(&id, true, cx);
            self.apply_agent_chat_events([send_failed()], window, cx);
        }
        cx.notify();
    }

    fn can_launch_agent_chat(&self) -> bool {
        !self.quit_started
            && !self.project_switch_waiting
            && self.agent_discovery_scope().is_some()
            && !self.agent_chat.sessions.loading_selection()
            && self.agent_chat.active.closing.is_none()
    }

    pub(crate) fn continue_agent_chat(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.can_launch_agent_chat() || !self.agent_chat.active.needs_continue() {
            return;
        }
        let Some((_, mut config)) = self.agent_launch_config() else {
            return;
        };
        config.resume = self
            .agent_chat
            .active
            .conversation
            .session
            .agent_session_id
            .clone();
        self.agent_chat.active.conversation.session.status = Status::Idle;
        self.launch_agent_chat(config, window, cx);
    }

    fn launch_agent_chat(&mut self, mut config: Config, window: &Window, cx: &mut Context<Self>) {
        if config.protocol == tempest_agent::preset::Protocol::Acp
            && let Some(root) = self.canonical_file_operation_root.clone()
        {
            config.acp_fs_host = Some(crate::agent_chat_fs::EditorFs::bind(root, cx));
        }
        let (send, receive) = mpsc::unbounded_channel();
        let resuming = config.resume.is_some();
        match Runtime::start(config, send) {
            Ok(runtime) => {
                let chat = &mut self.agent_chat.active;
                chat.session = Some(runtime);
                chat.events = Some(consume(chat.id.clone(), receive, window, cx));
                self.request_agent_chat_frame(window, cx);
            }
            Err(error) => {
                let event = if resuming {
                    AgentEvent::ResumeFailed(error.to_string())
                } else {
                    AgentEvent::TurnEnd(TurnEnd::Error(error.to_string()))
                };
                self.apply_agent_chat_events([event], window, cx);
            }
        }
    }

    pub(crate) fn stop_agent_chat_turn(&mut self) -> bool {
        let chat = &mut self.agent_chat.active;
        if chat.conversation.session.status != Status::Working {
            return false;
        }
        if !chat.stopping {
            chat.stopping = true;
            if let Some(session) = &chat.session {
                session.interrupt();
            }
        }
        true
    }

    pub(crate) fn shutdown_agent_chats(&mut self) -> Vec<BoxFuture<'static, ()>> {
        let panel = &mut self.agent_chat;
        let mut exits = panel.shutdown_discovery();
        for chat in std::iter::once(&mut panel.active).chain(panel.sessions.parked.values_mut()) {
            chat.events = None;
            let change = chat.conversation.session.cancel_pending();
            chat.conversation.sync_list(change);
            exits.extend(chat.session.take().map(|session| session.shutdown(true)));
            exits.extend(chat.closing.take().map(FutureExt::boxed));
        }
        exits
    }
}

pub(crate) fn consume(
    id: String,
    mut events: mpsc::UnboundedReceiver<AgentEvent>,
    window: &Window,
    cx: &Context<Foundation>,
) -> Task<()> {
    cx.spawn_in(window, async move |view, cx| {
        let mut pending = Vec::new();
        while let Some(first) = events.recv().await {
            pending.push(first);
            // Take the available burst. Events arriving during application wake
            // this same task and share the pending redraw.
            for _ in 0..events.len() {
                if let Ok(event) = events.try_recv() {
                    pending.push(event);
                }
            }
            if !cx
                .update(|window, app| {
                    view.update(app, |view, cx| {
                        view.apply_agent_chat_events_for(&id, pending.drain(..), window, cx);
                    })
                    .is_ok()
                })
                .unwrap_or(false)
            {
                break;
            }
        }
    })
}
