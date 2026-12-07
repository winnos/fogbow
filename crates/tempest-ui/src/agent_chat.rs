use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use gpui::{prelude::*, *};
use tempest_agent::{
    discovery::{self, Located},
    event::AgentEvent,
    preset::{InstallHint, PRESETS, Preset},
    session::{Config, Session},
};

use crate::{
    agent_chat_composer::Composer,
    agent_chat_list::Conversation,
    foundation::Foundation,
    state::{agent_chat::transcript::Status, dock::ToolWindowId},
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) const DEFAULT_AGENT: Preset = PRESETS[0];

pub(crate) struct Panel {
    pub(crate) conversation: Conversation,
    pub(crate) events: Option<Task<()>>,
    pub(crate) composer: Composer,
    pub(crate) session: Option<Session>,
    pub(crate) stopping: bool,
    discovery: Option<Discovery>,
    notify_pending: bool,
}

impl Panel {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self {
            conversation: Conversation::new(DEFAULT_AGENT.id),
            events: None,
            composer: Composer::new(focus),
            session: None,
            stopping: false,
            discovery: None,
            notify_pending: false,
        }
    }
}

struct Discovery {
    input: DiscoveryInput,
    located: Option<Located>,
    path: Option<OsString>,
}

#[derive(Clone, PartialEq, Eq)]
struct DiscoveryInput {
    root: PathBuf,
    directory: PathBuf,
    injected_path: Option<OsString>,
}

impl Foundation {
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
        let Some((root, directory, path)) = self.agent_discovery_scope() else {
            self.agent_chat.discovery = None;
            return;
        };
        if !self.dock.showing(ToolWindowId::AgentChat)
            || self.agent_chat.discovery.as_ref().is_some_and(|current| {
                current.input.root == root
                    && current.input.directory == directory
                    && current.input.injected_path.as_deref() == path
            })
        {
            return;
        }
        let input = DiscoveryInput {
            root: root.to_owned(),
            directory: directory.to_owned(),
            injected_path: path.map(OsStr::to_owned),
        };
        let lookup = crate::run_environment::path(
            input.injected_path.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        self.agent_chat.discovery = Some(Discovery {
            input: input.clone(),
            located: None,
            path: None,
        });
        let worker_input = input.clone();
        let locate = cx.background_executor().spawn(async move {
            let path = lookup.await.path;
            let located = discovery::locate(
                &DEFAULT_AGENT,
                None,
                &worker_input.root,
                &path,
                &worker_input.directory,
            );
            (located, path)
        });
        cx.spawn(async move |view, cx| {
            let (located, path) = locate.await;
            let _ = view.update(cx, |view, cx| {
                if view.agent_discovery_scope()
                    != Some((
                        input.root.as_path(),
                        input.directory.as_path(),
                        input.injected_path.as_deref(),
                    ))
                {
                    return;
                }
                if let Some(current) = &mut view.agent_chat.discovery
                    && current.input == input
                {
                    current.located = Some(located);
                    current.path = Some(path);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn agent_install_hint(&self) -> Option<InstallHint> {
        self.agent_discovery_scope()?;
        match self.agent_chat.discovery.as_ref()?.located.as_ref()? {
            Located::NotInstalled(hint) => *hint,
            _ => None,
        }
    }

    pub(crate) fn agent_install_command(&self) -> Option<&'static str> {
        Some(self.agent_install_hint()?.command)
    }

    pub(crate) fn agent_launch_config(&self) -> Option<Config> {
        self.agent_discovery_scope()?;
        let discovery = self.agent_chat.discovery.as_ref()?;
        let Located::Executable(executable) = discovery.located.as_ref()? else {
            return None;
        };
        Some(Config::new(
            discovery.input.root.clone(),
            discovery.input.directory.clone(),
            executable.clone(),
            discovery.path.clone()?,
        ))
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
        let located = self
            .agent_chat
            .discovery
            .as_ref()
            .and_then(|discovery| discovery.located.as_ref());
        let model = &self.agent_chat.conversation.session;
        let content = if !model.items().is_empty() {
            self.agent_chat_list(a, cx)
        } else {
            match located {
                Some(Located::Executable(_)) => section
                    .debug_selector(|| "agent-chat-empty".into())
                    .child(
                        div()
                            .debug_selector(|| "agent-chat-agent-name".into())
                            .text_color(color(a.theme.color.text_primary))
                            .child(DEFAULT_AGENT.name),
                    )
                    .child("No conversation yet")
                    .into_any_element(),
                Some(Located::NotInstalled(_)) => section
                    .debug_selector(|| "agent-chat-not-installed".into())
                    .child(format!(
                        "{} could not be found on the login-shell PATH.",
                        DEFAULT_AGENT.name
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
                    .child(format!("Checking for {}…", DEFAULT_AGENT.name))
                    .into_any_element(),
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_hidden()
            .child(content)
            .when(
                model.status != Status::ReadOnly
                    && (self.agent_chat.session.is_some()
                        || matches!(located, Some(Located::Executable(_)))),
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
        self.agent_chat.conversation.apply(events);
        let status = self.agent_chat.conversation.session.status;
        if status != Status::Working {
            self.agent_chat.stopping = false;
        }
        if matches!(status, Status::Exited | Status::ReadOnly) {
            self.agent_chat.session = None;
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
