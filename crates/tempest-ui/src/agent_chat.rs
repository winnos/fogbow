use std::{
    ffi::{OsStr, OsString},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::{FutureExt, channel::oneshot, future::BoxFuture};
use gpui::{prelude::*, *};
use tempest_agent::{
    discovery::{self, GeminiProbe, GeminiProbeError, Located},
    event::AgentEvent,
    preset::{AgentId, InstallHint, PRESETS},
    session::Config,
};

use crate::{
    agent_chat_composer::Composer,
    agent_chat_sessions::{Chat, Sessions},
    foundation::Foundation,
    project_switch::Shutdown,
    state::{
        agent_chat::{settings::LaunchSettings, transcript::Status},
        dock::ToolWindowId,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Panel {
    pub(crate) active: Chat,
    pub(crate) sessions: Sessions,
    pub(crate) composer: Composer,
    discovery: Option<Discovery>,
    gemini_probe: Arc<GeminiDiscovery>,
    notify_pending: bool,
}

impl Panel {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self {
            active: Chat::new(PRESETS[0].id),
            sessions: Sessions::default(),
            composer: Composer::new(focus),
            discovery: None,
            gemini_probe: Arc::default(),
            notify_pending: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn gemini_probe(&self) -> Arc<GeminiDiscovery> {
        self.gemini_probe.clone()
    }

    pub(crate) fn shutdown_discovery(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.discovery = None;
        self.gemini_probe.shutdown()
    }
}

#[derive(Default)]
pub(crate) struct GeminiDiscovery {
    cache: Mutex<GeminiProbe>,
    cancelled: AtomicBool,
    exits: Mutex<Vec<Shutdown>>,
}

impl GeminiDiscovery {
    pub(crate) fn probe(
        &self,
        executable: &Path,
        root: &Path,
        path: &OsStr,
        directory: &Path,
    ) -> Result<&'static str, GeminiProbeError> {
        let mut exits = self.exits.lock().unwrap();
        if self.cancelled.load(Ordering::Acquire) {
            return Err(GeminiProbeError::Failed);
        }
        // Register before starting the child so shutdown can always join it.
        let (_finished, exit) = oneshot::channel::<()>();
        exits.retain(|exit| exit.clone().now_or_never().is_none());
        exits.push(exit.map(drop).boxed().shared());
        drop(exits);
        self.cache.lock().unwrap().probe_cancellable(
            executable,
            root,
            path,
            directory,
            &self.cancelled,
        )
    }

    fn shutdown(&self) -> Vec<BoxFuture<'static, ()>> {
        let mut exits = self.exits.lock().unwrap();
        self.cancelled.store(true, Ordering::Release);
        exits.drain(..).map(FutureExt::boxed).collect()
    }
}

pub(crate) struct AgentStatus {
    pub(crate) label: String,
    pub(crate) working: usize,
}

#[derive(Clone)]
pub(crate) struct SelectionAttachment {
    pub(crate) path: PathBuf,
    pub(crate) lines: RangeInclusive<usize>,
    pub(crate) text: String,
}

impl AgentStatus {
    pub(crate) fn tint(&self, a: &ThemeAdapter) -> Hsla {
        color(if self.working > 0 {
            a.theme.color.status_busy
        } else {
            a.theme.color.text_secondary
        })
    }
}

struct Discovery {
    input: DiscoveryInput,
    resolved: Option<Resolved>,
    _task: Task<()>,
}

struct Resolved {
    located: Located,
    path: OsString,
    arguments: Result<Vec<OsString>, GeminiProbeError>,
}

#[derive(Clone, PartialEq, Eq)]
struct DiscoveryInput {
    root: PathBuf,
    directory: PathBuf,
    injected_path: Option<OsString>,
    launch: LaunchSettings,
}

impl Foundation {
    pub(crate) fn agent_chat_current_file(&self) -> Option<(&Path, Option<&tempest_text::Buffer>)> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let root = self.canonical_file_operation_root.as_deref()?;
        let path = doc.key()?.path().strip_prefix(root).ok()?;
        Some((path, doc.dirty.then_some(buffer)))
    }

    pub(crate) fn ask_agent_about_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_discovery_scope().is_none() {
            return;
        }
        self.commit_composition();
        let Some((path, _)) = self.agent_chat_current_file() else {
            return;
        };
        let Some((buffer, selections)) = self.visible_snapshot() else {
            return;
        };
        let Some(range) = selections
            .selections
            .iter()
            .find(|selection| !selection.is_empty())
            .map(|selection| selection.range())
        else {
            return;
        };
        let lines = buffer.byte_to_line(range.start) + 1..=buffer.byte_to_line(range.end - 1) + 1;
        let Ok(text) = buffer.slice(range) else {
            return;
        };
        let selection = SelectionAttachment {
            path: path.to_owned(),
            lines,
            text: text.to_string(),
        };
        self.show_tool_window(ToolWindowId::AgentChat, window, cx);
        let composer = &mut self.agent_chat.composer;
        composer.selection = Some(selection);
        composer.attachment_task = None;
        composer.attachment_error = None;
        self.focus_agent_chat_composer(window, cx);
    }

    pub(crate) fn agent_proposal_controls(
        &self,
        id: &str,
        row: usize,
        edit_index: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        use crate::state::agent_chat::transcript::{CardStatus, Content, RequestStatus};

        let status = self.agent_chat.chat(id).and_then(|chat| {
            let model = &chat.conversation.session;
            let item = model.items().get(row.checked_sub(model.dropped())?)?;
            let Content::Card { status, .. } = item.content else {
                return None;
            };
            Some((chat, item, status))
        });
        let text = match status {
            Some((chat, item, CardStatus::Request(RequestStatus::Pending)))
                if chat.session.is_some() && !chat.stopping =>
            {
                return self
                    .agent_chat_request_controls(id.to_owned(), row, item, Some(edit_index), a, cx)
                    .into_any_element();
            }
            Some((_, _, CardStatus::Request(outcome))) if outcome != RequestStatus::Pending => {
                crate::agent_chat_cards::request_outcome(outcome, true)
            }
            Some((_, _, CardStatus::Applied)) => "Applied",
            _ => "Cancelled",
        };
        div()
            .debug_selector(move || format!("agent-chat-diff-outcome-{text}"))
            .flex_shrink_0()
            .px(length(a.scales.space.step_2))
            .py(length(a.scales.space.step_1))
            .text_color(color(a.theme.color.text_secondary))
            .child(text)
            .into_any_element()
    }

    pub(crate) fn agent_chat_status(&self) -> Option<AgentStatus> {
        let panel = &self.agent_chat;
        let mut idle = None;
        let mut busy = None;
        let mut working = 0;
        for chat in std::iter::once(&panel.active).chain(panel.sessions.parked.values()) {
            if chat.started {
                let model = &chat.conversation.session;
                idle.get_or_insert(model.agent);
                if model.status == Status::Working {
                    busy.get_or_insert(model.agent);
                    working += 1;
                }
            }
        }
        let agent = busy.or(idle)?;
        let name = PRESETS.iter().find(|preset| preset.id == agent)?.name;
        let label = match working {
            0 => format!("{name} · idle"),
            1 => format!("{name} · working"),
            _ => format!("{working} agents working"),
        };
        Some(AgentStatus { label, working })
    }

    pub(crate) fn agent_discovery_scope(&self) -> Option<(&Path, &Path, Option<&OsStr>)> {
        let root = self.project_root.as_deref()?;
        if self.server_trust() != Some(true)
            || self.folder_trust.as_ref()?.answer_for(root) != Some(true)
        {
            return None;
        }
        Some((
            root,
            self.config_directory.as_deref()?,
            self.run_environment.as_deref(),
        ))
    }

    pub(crate) fn sync_agent_discovery(&mut self, cx: &mut Context<Self>) {
        let Some((root, directory, path)) = self.agent_discovery_scope().filter(|_| {
            !self.quit_started
                && !self.project_switch_waiting
                && self.dock.showing(ToolWindowId::AgentChat)
        }) else {
            self.agent_chat.discovery = None;
            return;
        };
        let launch = self.agent_discovery_settings();
        if self.agent_chat.discovery.as_ref().is_some_and(|current| {
            current.input.root == root
                && current.input.directory == directory
                && current.input.injected_path.as_deref() == path
                && current.input.launch == launch
        }) {
            return;
        }
        let input = DiscoveryInput {
            root: root.to_owned(),
            directory: directory.to_owned(),
            injected_path: path.map(OsStr::to_owned),
            launch,
        };
        let lookup = crate::run_environment::path(
            input.injected_path.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let worker_input = input.clone();
        let gemini_probe = self.agent_chat.gemini_probe.clone();
        let locate = cx.background_executor().spawn(async move {
            let path = lookup.await.path;
            let launch = &worker_input.launch;
            let located = discovery::locate(
                launch.preset,
                Some(Path::new(&launch.command)),
                &worker_input.root,
                &path,
                &worker_input.directory,
            );
            let arguments = match (&located, launch.preset.id) {
                (Located::Executable(executable), AgentId::Gemini) => gemini_probe
                    .probe(
                        executable,
                        &worker_input.root,
                        &path,
                        &worker_input.directory,
                    )
                    .map(|flag| vec![flag.into()]),
                _ => Ok(launch.arguments()),
            };
            Resolved {
                located,
                path,
                arguments,
            }
        });
        let expected = input.clone();
        let task = cx.spawn(async move |view, cx| {
            let resolved = locate.await;
            let _ = view.update(cx, |view, cx| {
                if view.agent_discovery_scope()
                    != Some((
                        expected.root.as_path(),
                        expected.directory.as_path(),
                        expected.injected_path.as_deref(),
                    ))
                {
                    return;
                }
                if let Some(current) = &mut view.agent_chat.discovery
                    && current.input == expected
                {
                    current.resolved = Some(resolved);
                    cx.notify();
                }
            });
        });
        self.agent_chat.discovery = Some(Discovery {
            input,
            resolved: None,
            _task: task,
        });
    }

    fn agent_discovery(&self) -> Option<&Discovery> {
        let (root, directory, path) = self.agent_discovery_scope()?;
        let current = self.agent_chat.discovery.as_ref()?;
        let input = &current.input;
        (input.root == root
            && input.directory == directory
            && input.injected_path.as_deref() == path
            && input.launch == self.agent_discovery_settings())
        .then_some(current)
    }

    fn agent_discovery_settings(&self) -> LaunchSettings {
        match self.agent_chat.active.listed {
            true => LaunchSettings::for_agent(
                &self.settings,
                self.agent_chat.active.conversation.session.agent,
            ),
            false => LaunchSettings::selected(&self.settings),
        }
    }

    fn agent_install_hint(&self) -> Option<InstallHint> {
        match &self.agent_discovery()?.resolved.as_ref()?.located {
            Located::NotInstalled(hint) => *hint,
            _ => None,
        }
    }

    pub(crate) fn agent_install_command(&self) -> Option<&'static str> {
        Some(self.agent_install_hint()?.command)
    }

    pub(crate) fn agent_launch_config(&self) -> Option<(AgentId, Config)> {
        let discovery = self.agent_discovery()?;
        let resolved = discovery.resolved.as_ref()?;
        let Located::Executable(executable) = &resolved.located else {
            return None;
        };
        let launch = &discovery.input.launch;
        let mut config = Config::new(
            discovery.input.root.clone(),
            discovery.input.directory.clone(),
            executable.clone(),
            resolved.path.clone(),
        );
        config.protocol = launch.preset.protocol;
        config.permission_mode = launch.mode;
        config.acp_args = resolved.arguments.as_ref().ok()?.clone();
        Some((launch.preset.id, config))
    }

    #[cfg(test)]
    pub(crate) fn agent_discovery_requested(&self) -> bool {
        self.agent_chat.discovery.is_some()
    }

    pub(crate) fn agent_chat_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        if crate::measurement::agent_chat_perf_active() {
            return self.agent_chat_list(a, cx);
        }
        let text = a.theme.color.text_muted;
        let section = div()
            .flex()
            .flex_col()
            .flex_1()
            .justify_center()
            .gap(length(a.scales.space.step_2))
            .p(length(a.scales.space.step_3))
            .text_color(color(text));
        if self.agent_discovery_scope().is_none() {
            return section
                .debug_selector(|| "agent-chat-untrusted".into())
                .child("Agent Chat is disabled in untrusted folders.")
                .into_any_element();
        }
        let selected = self.agent_discovery_settings().preset;
        let resolved = self
            .agent_discovery()
            .and_then(|discovery| discovery.resolved.as_ref());
        let located = resolved.map(|resolved| &resolved.located);
        let model = &self.agent_chat.active.conversation.session;
        let content = if self.agent_chat.sessions.loading_selection() {
            section.child("Loading conversation…").into_any_element()
        } else if !model.items().is_empty() {
            self.agent_chat_list(a, cx)
        } else if selected.id == AgentId::Custom && self.settings.agents_custom_command.is_empty() {
            section
                .debug_selector(|| "agent-chat-custom-command-needed".into())
                .child("Set a command in Settings → Tools → Agents")
                .into_any_element()
        } else if let Some(error) = resolved.and_then(|resolved| resolved.arguments.as_ref().err())
        {
            section
                .debug_selector(|| "agent-chat-agent-check-failed".into())
                .child(error.to_string())
                .into_any_element()
        } else {
            match located {
                Some(Located::Executable(_)) => section
                    .debug_selector(|| "agent-chat-empty".into())
                    .child(
                        div()
                            .debug_selector(|| "agent-chat-agent-name".into())
                            .text_color(color(a.theme.color.text_primary))
                            .child(selected.name),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(length(a.scales.space.step_1))
                            .child("No conversation yet")
                            .child(
                                div()
                                    .debug_selector(|| "agent-chat-empty-hint".into())
                                    .text_size(length(a.scales.typography.ui_sm.size))
                                    .line_height(length(a.scales.typography.ui_sm.line))
                                    .child("Ask about the current file · type @ to add files"),
                            ),
                    )
                    .into_any_element(),
                Some(Located::NotInstalled(_)) => section
                    .debug_selector(|| "agent-chat-not-installed".into())
                    .child(format!(
                        "{} could not be found on the login-shell PATH.",
                        selected.name
                    ))
                    .children(self.agent_install_hint().map(|hint| {
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(length(a.scales.space.step_2))
                            .child(
                                div()
                                    .debug_selector(|| "agent-chat-install-command".into())
                                    .font(a.font(true, &a.scales.typography.code_sm, false))
                                    .child(hint.command),
                            )
                            .children(hint.note)
                            .child(copy_button("agent-chat-copy-install", a).on_click(
                                |_, window, cx| {
                                    window.dispatch_action(
                                        Box::new(crate::actions::CopyAgentInstallCommand),
                                        cx,
                                    );
                                },
                            ))
                    }))
                    .into_any_element(),
                Some(Located::NeedsTrustedProject) => section
                    .debug_selector(|| "agent-chat-untrusted".into())
                    .child("Open a trusted project to check")
                    .into_any_element(),
                None => section
                    .debug_selector(|| "agent-chat-checking".into())
                    .child(format!("Checking for {}…", selected.name))
                    .into_any_element(),
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_hidden()
            .child(self.agent_chat_sessions_view(a, cx))
            .child(content)
            .when(
                !self.agent_chat.sessions.loading_selection()
                    && self.agent_chat.active.closing.is_none()
                    && !self.agent_chat.active.needs_continue()
                    && model.status != Status::ReadOnly
                    && (self.agent_chat.active.session.is_some()
                        || resolved.is_some_and(|resolved| {
                            matches!(resolved.located, Located::Executable(_))
                                && resolved.arguments.is_ok()
                        })),
                |el| el.child(self.agent_chat_turn_controls(a, cx)),
            )
            .into_any_element()
    }

    pub(crate) fn apply_agent_chat_events(
        &mut self,
        events: impl IntoIterator<Item = AgentEvent>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.agent_chat.active.id.clone();
        self.apply_agent_chat_events_for(&id, events, window, cx);
    }

    pub(crate) fn apply_agent_chat_events_for(
        &mut self,
        id: &str,
        events: impl IntoIterator<Item = AgentEvent>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.agent_chat.chat_mut(id) else {
            return;
        };
        let mut save = false;
        let mut started = false;
        let mut changed = Vec::new();
        let first = chat.conversation.session.dropped() + chat.conversation.session.items().len();
        let live = chat.session.is_some();
        let previous_status = chat.conversation.session.status;
        chat.conversation.apply(events.into_iter().inspect(|event| {
            match event {
                AgentEvent::FileChanged(path) => changed.push(path.clone()),
                AgentEvent::AppliedEdit {
                    edit: Some(edit), ..
                } => changed.push(edit.path.clone()),
                _ => {}
            }
            started |= matches!(event, AgentEvent::SessionReady { .. })
                || (live
                    && matches!(
                        event,
                        AgentEvent::TextDelta(_)
                            | AgentEvent::PermissionRequest { .. }
                            | AgentEvent::MultiEditPermission { .. }
                            | AgentEvent::WriteRequest { .. }
                    ));
            save |= matches!(
                event,
                AgentEvent::SessionReady { .. }
                    | AgentEvent::TurnEnd(_)
                    | AgentEvent::Exited { .. }
                    | AgentEvent::ProtocolError(_)
                    | AgentEvent::ResumeFailed(_)
                    | AgentEvent::AuthRequired
            );
        }));
        chat.started |= started;
        let model = &mut chat.conversation.session;
        if model.status == Status::Exited && model.agent_session_id.is_some() && !model.can_load {
            model.status = Status::ReadOnly;
        }
        let status = model.status;
        let previews: Vec<_> = model
            .items()
            .iter()
            .enumerate()
            .skip(first.saturating_sub(model.dropped()))
            .filter_map(|(index, item)| {
                (item.request_id.is_some() && item.edit.is_some())
                    .then_some(model.dropped() + index)
            })
            .collect();
        if status != Status::Working {
            chat.stopping = false;
        }
        chat.dirty = true;
        if status != previous_status {
            self.refresh_agent_chat_session_menu(id);
        }
        if matches!(status, Status::Exited | Status::ReadOnly) {
            self.reap_agent_chat(id, true, cx);
        }
        if save && status != Status::Working {
            self.save_agent_chat(id, cx);
        }
        for row in previews {
            self.prepare_agent_chat_preview(id, row, cx);
        }
        if !changed.is_empty() {
            self.refresh_agent_edit_outputs(changed, cx);
        }
        self.start_next_agent_parse(window, cx);
        self.request_agent_chat_frame(window, cx);
    }

    pub(crate) fn request_agent_chat_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.agent_chat.notify_pending {
            return;
        }
        // Events have already reached the model. Only the redraw waits for a frame.
        self.agent_chat.notify_pending = true;
        let view = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = view.update(cx, |view, cx| {
                view.agent_chat.notify_pending = false;
                cx.notify();
            });
        });
    }
}

pub(crate) fn copy_button(id: &'static str, a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px(length(a.scales.space.step_2))
        .py(length(a.scales.space.step_1))
        .rounded(length(a.scales.radius.sm))
        .bg(color(a.theme.color.surface_chrome))
        .text_color(color(a.theme.color.text_primary))
        .hover(|style| style.bg(color(a.theme.color.fill_hover)))
        .cursor_pointer()
        .child("Copy")
}
