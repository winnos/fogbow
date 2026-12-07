//! Bind the project transcript store to the Agent Chat session list.

use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use futures::FutureExt;
use gpui::{prelude::*, *};
use tempest_agent::{
    event::{AgentEvent, TurnEnd},
    preset::{AgentId, PRESETS},
};

use crate::{
    agent_chat::Panel,
    agent_chat_bridge::Runtime,
    agent_chat_list::Conversation,
    foundation::Foundation,
    project_switch::Shutdown,
    state::{
        agent_chat::{
            store::{Store, Summary},
            transcript::{self, Status},
        },
        dock::ToolWindowId,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Chat {
    pub(crate) id: String,
    pub(crate) parse_owner: u64,
    pub(crate) conversation: Conversation,
    pub(crate) session: Option<Runtime>,
    pub(crate) events: Option<Task<()>>,
    pub(crate) closing: Option<Shutdown>,
    pub(crate) stopping: bool,
    pub(crate) listed: bool,
    pub(crate) started: bool,
    pub(crate) dirty: bool,
    created_ms: u64,
    updated_ms: u64,
    saving: bool,
}

impl Chat {
    pub(crate) fn new(agent: AgentId) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            id: format!(
                "{:x}-{:x}-{:x}",
                now.as_nanos(),
                std::process::id(),
                sequence
            ),
            parse_owner: sequence,
            conversation: Conversation::new(agent),
            session: None,
            events: None,
            closing: None,
            stopping: false,
            listed: false,
            started: false,
            dirty: false,
            created_ms: now.as_millis() as u64,
            updated_ms: 0,
            saving: false,
        }
    }

    fn restored(summary: Summary, session: transcript::Session) -> Self {
        Self {
            id: summary.id,
            conversation: Conversation::from_session(session),
            created_ms: summary.created_ms,
            updated_ms: summary.updated_ms,
            listed: true,
            ..Self::new(summary.agent)
        }
    }

    pub(crate) fn needs_continue(&self) -> bool {
        self.session.is_none()
            && self.closing.is_none()
            && self.conversation.session.can_load
            && self.conversation.session.status != Status::ReadOnly
    }

    fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            agent: self.conversation.session.agent,
            title: self.conversation.session.title.clone(),
            created_ms: self.created_ms,
            updated_ms: self.updated_ms,
        }
    }

    fn snapshot(&mut self) -> (Summary, transcript::Session) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        self.updated_ms = (now.as_millis() as u64).max(self.updated_ms.saturating_add(1));
        (self.summary(), self.conversation.session.clone())
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ProjectStore {
    root: PathBuf,
    support: PathBuf,
}

impl ProjectStore {
    fn open(&self) -> io::Result<Store> {
        Store::open(&self.support, &self.root)
    }

    fn save(&self, summary: &Summary, session: &transcript::Session) -> io::Result<()> {
        self.open()?
            .save(&summary.id, session, summary.created_ms, summary.updated_ms)
    }
}

#[derive(Default)]
pub(crate) struct Sessions {
    pub(crate) parked: BTreeMap<String, Chat>,
    index: Vec<Summary>,
    scope: Option<ProjectStore>,
    selection: Option<Task<()>>,
    error: Option<&'static str>,
}

impl Sessions {
    pub(crate) fn loading_selection(&self) -> bool {
        self.selection.is_some()
    }

    fn remember(&mut self, summary: Summary) {
        self.index.retain(|entry| entry.id != summary.id);
        self.index.insert(0, summary);
    }
}

impl Panel {
    pub(crate) fn chat(&self, id: &str) -> Option<&Chat> {
        if self.active.id == id {
            Some(&self.active)
        } else {
            self.sessions.parked.get(id)
        }
    }

    pub(crate) fn chat_mut(&mut self, id: &str) -> Option<&mut Chat> {
        if self.active.id == id {
            Some(&mut self.active)
        } else {
            self.sessions.parked.get_mut(id)
        }
    }
}

impl Foundation {
    fn agent_store_scope(&self) -> Option<ProjectStore> {
        let (root, support, _) = self.agent_discovery_scope()?;
        Some(ProjectStore {
            root: root.to_owned(),
            support: support.to_owned(),
        })
    }

    pub(crate) fn sync_agent_session_index(&mut self, cx: &mut Context<Self>) {
        if !self.dock.showing(ToolWindowId::AgentChat) {
            return;
        }
        let Some(scope) = self.agent_store_scope() else {
            return;
        };
        if self.agent_chat.sessions.scope.as_ref() == Some(&scope) {
            return;
        }
        self.agent_chat.sessions.scope = Some(scope.clone());
        let project = scope.clone();
        let load = cx.background_spawn(async move { project.open()?.list() });
        cx.spawn(async move |view, cx| {
            let index = load.await;
            let _ = view.update(cx, |view, cx| {
                if view.agent_store_scope().as_ref() != Some(&scope) {
                    return;
                }
                let sessions = &mut view.agent_chat.sessions;
                match index {
                    Ok(index) => {
                        for entry in index {
                            if !sessions.index.iter().any(|current| current.id == entry.id) {
                                sessions.index.push(entry);
                            }
                        }
                    }
                    Err(_) => sessions.error = Some("Could not read saved sessions."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn remember_active_agent_chat(&mut self) {
        self.agent_chat.active.listed = true;
        self.agent_chat.active.dirty = true;
        self.agent_chat
            .sessions
            .remember(self.agent_chat.active.summary());
    }

    pub(crate) fn save_agent_chat(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(scope) = self.agent_store_scope() else {
            return;
        };
        let Some(chat) = self
            .agent_chat
            .chat_mut(id)
            .filter(|chat| chat.listed && chat.dirty)
        else {
            return;
        };
        let (summary, snapshot) = chat.snapshot();
        chat.saving = true;
        chat.dirty = false;
        let id = summary.id.clone();
        let updated_ms = summary.updated_ms;
        let project = scope.clone();
        let save = cx.background_spawn(async move { project.save(&summary, &snapshot) });
        cx.spawn(async move |view, cx| {
            let result = save.await;
            let _ = view.update(cx, |view, cx| {
                let Some(chat) = view.agent_chat.chat_mut(&id) else {
                    return;
                };
                if chat.updated_ms == updated_ms {
                    chat.saving = false;
                    chat.dirty |= result.is_err();
                    if result.is_err() {
                        view.agent_chat.sessions.error = Some("Could not save the session.");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn flush_agent_chat(&mut self) {
        let Some(scope) = self.agent_store_scope() else {
            return;
        };
        let panel = &mut self.agent_chat;
        for chat in std::iter::once(&mut panel.active).chain(panel.sessions.parked.values_mut()) {
            if chat.listed && (chat.dirty || chat.saving) {
                let (summary, snapshot) = chat.snapshot();
                chat.saving = false;
                chat.dirty = scope.save(&summary, &snapshot).is_err();
                if chat.dirty {
                    panel.sessions.error = Some("Could not save the session.");
                }
            }
        }
    }

    fn switch_agent_chat(&mut self, next: Chat, window: &Window, cx: &mut Context<Self>) {
        self.blur_agent_chat_composer();
        self.agent_chat.composer.clear();
        self.agent_chat.sessions.selection = None;
        let previous = std::mem::replace(&mut self.agent_chat.active, next);
        if previous.listed {
            self.agent_chat
                .sessions
                .parked
                .insert(previous.id.clone(), previous);
        }
        self.sync_agent_discovery(cx);
        self.start_next_agent_parse(window, cx);
        cx.notify();
    }

    fn close_agent_chat(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chat = &mut self.agent_chat.active;
        let id = chat.id.clone();
        chat.events = None;
        chat.stopping = false;
        self.reap_agent_chat(&id, false, cx);
        let chat = &mut self.agent_chat.active;
        if chat.conversation.session.status == Status::Working {
            chat.conversation
                .apply([AgentEvent::TurnEnd(TurnEnd::Cancelled)]);
        }
        if !chat.conversation.session.can_load {
            chat.conversation.session.status = Status::ReadOnly;
        }
        chat.dirty = true;
        self.save_agent_chat(&id, cx);
        self.switch_agent_chat(
            Chat::new(self.settings.agents_default.preset().id),
            window,
            cx,
        );
    }

    pub(crate) fn reap_agent_chat(&mut self, id: &str, immediate: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.agent_chat.chat_mut(id) else {
            return;
        };
        let Some(process) = chat.session.take() else {
            return;
        };
        let exit = process.shutdown(immediate).shared();
        chat.closing = Some(exit.clone());
        let id = id.to_owned();
        cx.spawn(async move |view, cx| {
            exit.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(chat) = view.agent_chat.chat_mut(&id) {
                    chat.closing = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn select_agent_chat(
        &mut self,
        id: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.agent_store_scope() else {
            return;
        };
        let panel = &mut self.agent_chat;
        panel.sessions.selection = None;
        if panel.active.id == id {
            cx.notify();
            return;
        }
        if let Some(chat) = panel.sessions.parked.remove(&id) {
            self.switch_agent_chat(chat, window, cx);
            return;
        }
        let project = scope.clone();
        let load = cx.background_spawn(async move {
            let saved = project.open()?.load(&id)?;
            Ok::<_, io::Error>(saved.map(|saved| (saved.summary.clone(), saved.into_session())))
        });
        panel.sessions.selection = Some(cx.spawn_in(window, async move |view, cx| {
            let saved = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                if view.agent_store_scope().as_ref() != Some(&scope) {
                    return;
                }
                view.agent_chat.sessions.selection = None;
                match saved {
                    Ok(Some((summary, session))) => {
                        view.switch_agent_chat(Chat::restored(summary, session), window, cx);
                    }
                    _ => {
                        view.agent_chat.sessions.error = Some("Could not open the saved session.");
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn agent_chat_sessions_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let panel = &self.agent_chat;
        let session = &panel.active.conversation.session;
        let mut header = div()
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_1))
            .p(length(a.scales.space.step_2))
            .border_b(length(a.scales.border.hairline))
            .border_color(color(a.theme.color.border_subtle));
        if panel.active.listed || panel.sessions.loading_selection() {
            header = header.child(
                session_button("agent-chat-new-session", "New session", a).on_click(cx.listener(
                    |view, _, window, cx| {
                        let next = Chat::new(view.settings.agents_default.preset().id);
                        view.switch_agent_chat(next, window, cx);
                    },
                )),
            );
        }
        if panel.active.listed && !panel.sessions.loading_selection() {
            header = header.child(
                session_button("agent-chat-close-session", "Close session", a).on_click(
                    cx.listener(|view, _, window, cx| {
                        view.close_agent_chat(window, cx);
                    }),
                ),
            );
        }
        if !panel.sessions.loading_selection() && panel.active.needs_continue() {
            let can_start = self.agent_launch_config().is_some();
            header = header.child(session_button("agent-chat-continue", "Continue", a).when(
                can_start,
                |button| {
                    button.on_click(cx.listener(|view, _, window, cx| {
                        view.continue_agent_chat(window, cx);
                    }))
                },
            ));
        }
        if session.status == Status::ReadOnly {
            header = header.child("Read-only session");
        }
        header
            .child(
                div()
                    .id("agent-chat-sessions")
                    .flex()
                    .flex_col()
                    .max_h(length(a.scales.metric.dock_height_min))
                    .overflow_y_scroll()
                    .gap(length(a.scales.space.step_1))
                    .children(panel.sessions.index.iter().map(|summary| {
                        let id = summary.id.clone();
                        let selector = format!("agent-chat-session-{id}");
                        let agent = PRESETS
                            .iter()
                            .find(|preset| preset.id == summary.agent)
                            .unwrap();
                        let busy = panel.chat(&id).is_some_and(|chat| {
                            chat.conversation.session.status == Status::Working
                        });
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .flex()
                            .items_center()
                            .gap(length(a.scales.space.step_1))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .px(length(a.scales.space.step_2))
                            .py(length(a.scales.space.step_1))
                            .bg(color(if panel.active.id == id {
                                a.theme.color.fill_hover
                            } else {
                                a.theme.color.surface_chrome
                            }))
                            .child(div().min_w(Pixels::ZERO).flex_1().truncate().child(format!(
                                "{} · {}",
                                summary.title.as_deref().unwrap_or("Untitled session"),
                                agent.name
                            )))
                            .when(busy, |row| {
                                row.child(
                                    div()
                                        .debug_selector(|| "agent-chat-session-busy".into())
                                        .flex_shrink_0()
                                        .text_color(color(a.theme.color.status_busy))
                                        .child("●"),
                                )
                            })
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.select_agent_chat(id.clone(), window, cx);
                            }))
                    })),
            )
            .children(panel.sessions.error)
    }
}

pub(crate) fn session_button(
    id: &'static str,
    text: &'static str,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px(length(a.scales.space.step_2))
        .py(length(a.scales.space.step_1))
        .rounded(length(a.scales.radius.sm))
        .bg(color(a.theme.color.surface_chrome))
        .hover(|style| style.bg(color(a.theme.color.fill_hover)))
        .cursor_pointer()
        .child(text)
}
