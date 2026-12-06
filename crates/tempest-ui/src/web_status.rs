use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        menu::Row,
        settings_dialog::Page,
        tooltip::Rect,
        web_lsp::primary,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
use tempest_lsp::{lifecycle::State, web::ServerKind};

pub(crate) const INSTALL_HINT: &str = "npm i -g vscode-langservers-extracted";

pub(crate) fn install_command(detail: &str) -> Option<(&str, &str)> {
    let (reason, command) = detail.strip_suffix('`')?.split_once(". Run `")?;
    (!command.is_empty() && !command.contains('`')).then_some((reason, command))
}

#[derive(Default)]
pub(crate) struct Widget {
    bounds: Rc<Cell<Rect>>,
    menu_generation: Option<usize>,
}

pub(crate) fn server_name(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Css => "CSS",
        ServerKind::Html => "HTML",
        ServerKind::Tailwind => "Tailwind CSS",
        ServerKind::Vue => "Vue",
        ServerKind::Angular => "Angular",
        ServerKind::Svelte => "Svelte",
        ServerKind::Python => "Python",
        ServerKind::Ruff => "Ruff",
        ServerKind::Rust => "Rust",
    }
}

pub(crate) fn server_detail(state: Option<&State>) -> &str {
    match state {
        Some(State::Starting) => "Starting",
        Some(State::Ready { .. }) => "Running",
        Some(State::NotFound(reason) | State::Stopped(reason)) => reason,
        None => "Not started",
    }
}

fn segment_label(kind: ServerKind, state: Option<&State>, waiting_for_trust: bool) -> String {
    let name = server_name(kind);
    if let Some(State::NotFound(reason)) = state
        && crate::framework_lsp::needs_trust(kind, reason)
    {
        return format!("{name} · needs trust");
    }
    if kind == ServerKind::Rust && state.is_none() && waiting_for_trust {
        return format!("{name} · needs trust");
    }
    let suffix = match state {
        Some(State::Starting) => "starting",
        Some(State::Ready { .. }) => return name.into(),
        Some(State::NotFound(_)) => "not installed",
        Some(State::Stopped(_)) => "failed",
        None if waiting_for_trust => "waiting for trust",
        None => "not started",
    };
    format!("{name} · {suffix}")
}

fn info_row(label: String) -> Row {
    let mut row = Row::choice(label, 0);
    row.enabled = false;
    row
}

impl Foundation {
    pub(crate) fn active_web_server_kind(&self) -> Option<ServerKind> {
        self.project_root.as_ref()?;
        let doc = self.documents.active()?;
        if primary(&doc.path).is_some_and(|(kind, _)| kind == ServerKind::Python) {
            return None;
        }
        if crate::angular::language(&doc.path) == Some("typescript")
            && self.web_lsp.angular.angular(&doc.path)
        {
            return Some(ServerKind::Angular);
        }
        primary(&doc.path).map(|(kind, _)| kind).or_else(|| {
            (self.web_server_state(ServerKind::Tailwind).is_some()
                && crate::state::tailwind::language(&doc.path).is_some())
            .then_some(ServerKind::Tailwind)
        })
    }

    pub(crate) fn web_server_status_label(&self) -> Option<String> {
        let kind = self.active_web_server_kind()?;
        if !crate::framework_lsp::setting(&self.settings, kind) {
            return Some(format!("{} · disabled", server_name(kind)));
        }
        Some(segment_label(
            kind,
            self.web_server_state(kind),
            self.server_trust().is_none(),
        ))
    }

    pub(crate) fn web_server_status(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        let label = self.web_server_status_label()?;
        let bounds = self.web_lsp.widget.bounds.clone();
        Some(
            div()
                .id("web-server-status")
                .debug_selector(|| "web-server-status".into())
                .relative()
                .flex_shrink_0()
                .cursor_pointer()
                .hover(|el| el.text_color(color(a.theme.color.text_primary)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(actions::WebLanguageServerMenu), cx)
                })
                .child(label)
                .child(
                    canvas(
                        move |rect, _, _| {
                            bounds.set(Rect {
                                x: rect.origin.x.into(),
                                y: rect.origin.y.into(),
                                width: rect.size.width.into(),
                                height: rect.size.height.into(),
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top(length(a.scales.space.step_0))
                    .left(length(a.scales.space.step_0))
                    .size_full(),
                ),
        )
    }

    pub(crate) fn toggle_web_language_server_menu(&mut self, cx: &mut Context<Self>) {
        let context = self.action_context();
        let anchor = self.web_lsp.widget.bounds.get();
        let Some(kind) = self.active_web_server_kind() else {
            return;
        };
        if anchor.width <= 0.
            || !ActionId::WebLanguageServerMenu
                .spec()
                .enabled(&context, true)
        {
            return;
        }
        if self.web_language_server_menu_visible() {
            self.dismiss_menu(cx);
            return;
        }
        self.commit_composition();
        let state = self.web_server_state(kind);
        let detail = if state.is_none() && self.server_trust().is_none() {
            "Waiting for folder trust"
        } else {
            server_detail(state)
        };
        let mut rows = if kind == ServerKind::Tailwind {
            vec![info_row(format!("{} · {detail}", server_name(kind)))]
        } else if let Some((reason, command)) = install_command(detail) {
            vec![info_row(reason.into()), info_row(command.into())]
        } else if matches!(state, Some(State::NotFound(_) | State::Stopped(_))) {
            vec![info_row(detail.into())]
        } else {
            vec![info_row(format!("{} · {detail}", server_name(kind)))]
        };
        if !crate::framework_lsp::setting(&self.settings, kind) {
            rows = vec![info_row(format!("{} · disabled", server_name(kind)))];
        }
        if kind == ServerKind::Vue
            && crate::framework_lsp::setting(&self.settings, kind)
            && self.server_trust() == Some(true)
            && let Some((session, _, _)) = self.web_ready_session(kind)
            && let Some(detail) = session.vue_plugin_status()
        {
            rows.push(info_row(detail.into()));
        }
        if kind != ServerKind::Tailwind
            && let Some(state) = self.web_server_state(ServerKind::Tailwind)
        {
            rows.push(info_row(format!(
                "Tailwind CSS · {}",
                server_detail(Some(state))
            )));
        }
        if kind == ServerKind::Html
            && self
                .documents
                .active()
                .is_some_and(|doc| self.web_lsp.angular.angular(&doc.path))
        {
            let detail = if self.settings.angular_language_server {
                server_detail(self.web_server_state(ServerKind::Angular))
            } else {
                "disabled"
            };
            rows.push(info_row(format!("Angular · {detail}")));
        }
        rows.push(Row::separator());
        if kind == ServerKind::Rust {
            if context.rust_analyzer_install_available {
                // Place Copy immediately after the reason and command.
                rows.insert(
                    2,
                    Row::action(ActionId::CopyRustAnalyzerInstallCommand, &context, true),
                );
            }
            let mut restart = Row::choice("Restart Rust Language Server".into(), 0);
            restart.enabled = self.rust_analyzer_restartable();
            rows.extend([restart, Row::action(ActionId::RustSettings, &context, true)]);
        } else {
            let settings = if tempest_lsp::framework::name(kind).is_some() {
                ActionId::FrameworksSettings
            } else {
                ActionId::WebLanguageSettings
            };
            rows.extend([
                Row::action(ActionId::RestartWebLanguageServers, &context, true),
                Row::action(settings, &context, true),
            ]);
        }
        self.open_choice_menu(rows, anchor, cx);
        self.web_lsp.widget.menu_generation = Some(self.menu_generation);
    }

    pub(crate) fn web_language_server_menu_visible(&self) -> bool {
        self.menu.is_some() && self.web_lsp.widget.menu_generation == Some(self.menu_generation)
    }

    fn rust_analyzer_restartable(&self) -> bool {
        self.web_servers_restartable() && self.web_ready_session(ServerKind::Rust).is_some()
    }

    pub(crate) fn pick_rust_analyzer_restart(&mut self, cx: &mut Context<Self>) {
        self.clear_menu(cx);
        if self.active_web_server_kind() == Some(ServerKind::Rust)
            && self.rust_analyzer_restartable()
        {
            self.commit_composition();
            self.retire_web_language_server(ServerKind::Rust, cx);
        }
    }

    pub(crate) fn register_web_language_actions(
        &self,
        el: Stateful<Div>,
        context: &ActionContext,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        el.when(
            ActionId::WebLanguageServerMenu
                .spec()
                .enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::WebLanguageServerMenu, _, cx| {
                        this.toggle_web_language_server_menu(cx);
                    }),
                )
            },
        )
        .when(
            ActionId::RestartWebLanguageServers
                .spec()
                .enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::RestartWebLanguageServers, _, cx| {
                        this.restart_web_language_servers(cx);
                    }),
                )
            },
        )
        .when(
            ActionId::WebLanguageSettings.spec().enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::WebLanguageSettings, window, cx| {
                        this.open_settings_dialog(Page::WebLanguages, window, cx);
                    }),
                )
            },
        )
        .when(
            ActionId::CopyRustAnalyzerInstallCommand
                .spec()
                .enabled(context, true),
            |el| {
                el.on_action(cx.listener(
                    |this, _: &actions::CopyRustAnalyzerInstallCommand, _, cx| {
                        if let Some(command) = this.rust_analyzer_install_command() {
                            crate::clipboard_history::write(
                                ClipboardItem::new_string(command.into()),
                                cx,
                            );
                        }
                    },
                ))
            },
        )
    }

    pub(crate) fn rust_analyzer_install_command(&self) -> Option<&str> {
        if self.active_web_server_kind()? != ServerKind::Rust {
            return None;
        }
        let State::NotFound(detail) = self.web_server_state(ServerKind::Rust)? else {
            return None;
        };
        install_command(detail).map(|(_, command)| command)
    }
}

#[cfg(test)]
#[path = "web_status_tests.rs"]
mod tests;
