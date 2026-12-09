use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::Environment,
        menu::Row,
        server_memory::{self, Readout},
        settings_write::edit_number,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};
use fogbow_lsp::lifecycle::{ServerId, State};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

enum Reading {
    Live {
        server: ServerId,
        generation: u64,
        readout: Readout,
    },
    Seeded(Readout),
}

struct OutOfMemory {
    epoch: u64,
    limit_mb: u32,
    error: Option<String>,
}

pub(crate) struct Host {
    pub(crate) override_mb: Option<u32>,
    pub(crate) running_limit_mb: Option<u32>,
    pub(crate) frozen: Option<bool>,
    reading: Option<Reading>,
    bounds: Rc<Cell<Rect>>,
    menu_generation: Option<usize>,
    out_of_memory: Option<OutOfMemory>,
    pub(crate) physical_mb: Option<u64>,
}

impl Host {
    pub(crate) fn new() -> Self {
        Self {
            override_mb: fogbow_lsp::lifecycle::memory_override(),
            running_limit_mb: None,
            frozen: None,
            reading: None,
            bounds: Rc::default(),
            menu_generation: None,
            out_of_memory: None,
            physical_mb: None,
        }
    }
}

impl Foundation {
    pub(crate) fn session_environment(&self) -> Environment {
        let mut environment = self.lsp_environment.clone();
        environment.vue_typescript_plugin = self.settings.vue_language_server;
        environment.memory_mb = self.configured_memory_limit_mb();
        environment
    }

    fn configured_memory_limit_mb(&self) -> u32 {
        server_memory::start_limit(
            self.server_memory.override_mb,
            self.settings.typescript_max_memory,
        )
    }

    pub fn freeze_server_memory_for_driver(&mut self) {
        self.server_memory.frozen = Some(true);
        self.server_memory.reading = None;
    }

    pub fn seed_server_memory(&mut self, readout: Option<Readout>) {
        self.freeze_server_memory_for_driver();
        self.server_memory.reading = readout.map(Reading::Seeded);
    }

    fn current_memory_generation(&self, server: ServerId, generation: u64) -> bool {
        self.lsp_status.server == Some(server)
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|connection| connection.generation == generation)
    }

    pub(crate) fn receive_server_memory(
        &mut self,
        server: ServerId,
        generation: u64,
        readout: Readout,
        cx: &mut Context<Self>,
    ) {
        if self
            .server_memory
            .frozen
            .unwrap_or(cfg!(test) || cx.is_test())
            || !self.current_memory_generation(server, generation)
        {
            return;
        }
        self.server_memory.reading = Some(Reading::Live {
            server,
            generation,
            readout,
        });
        cx.notify();
    }

    pub(crate) fn visible_server_memory(&self) -> Option<&Readout> {
        if !cfg!(target_os = "macos") || !matches!(self.lsp_status.state, Some(State::Ready { .. }))
        {
            return None;
        }
        match self.server_memory.reading.as_ref()? {
            Reading::Live {
                server,
                generation,
                readout,
            } if self.current_memory_generation(*server, *generation) => Some(readout),
            Reading::Seeded(readout) => Some(readout),
            _ => None,
        }
    }

    pub(crate) fn server_memory_tooltip(&self, status: Option<String>) -> Option<String> {
        let limit_pending = self.lsp_status.connection.is_some()
            && self
                .server_memory
                .running_limit_mb
                .is_some_and(|running| running != self.configured_memory_limit_mb());
        let tooltip = [
            self.visible_server_memory()
                .map(|readout| readout.tooltip.clone()),
            status,
            limit_pending.then(|| "Memory limit changed · restart to apply".into()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        (!tooltip.is_empty()).then_some(tooltip)
    }

    pub(crate) fn server_memory_status(&self, a: &ThemeAdapter) -> Option<Div> {
        let reading = self.visible_server_memory()?;
        let tint = if reading.warning {
            a.theme.color.status_memory_warning
        } else {
            a.theme.color.text_secondary
        };
        Some(
            div()
                .debug_selector(|| "status-typescript-memory".into())
                .text_color(color(tint))
                .child(format!("· {}", reading.text)),
        )
    }

    pub(crate) fn clear_typescript_widget_overlays(&mut self, cx: &mut Context<Self>) {
        self.tooltips
            .clear_targets(&["language-server-status", "typescript-memory-notice"]);
        if self.menu.is_some() && self.server_memory.menu_generation == Some(self.menu_generation) {
            self.menu = None;
            self.menu_generation += 1;
            cx.notify();
        }
    }

    pub(crate) fn toggle_typescript_server_menu(&mut self, cx: &mut Context<Self>) {
        let context = self.action_context();
        let anchor = self.server_memory.bounds.get();
        if anchor.width <= 0.
            || context.dialog_open
            || !context.has_project
            || !self.typescript_serves_active_document()
        {
            return;
        }
        if self.menu.is_some() && self.server_memory.menu_generation == Some(self.menu_generation) {
            self.dismiss_menu(cx);
            return;
        }
        self.commit_composition();
        let mut rows = Vec::new();
        if self.out_of_memory().is_some() {
            let mut more = Row::action(ActionId::RestartServerWithMoreMemory, &context, true);
            more.label = Some("Restart with More Memory".into());
            rows.push(more);
        }
        rows.push(Row::action(ActionId::RestartLanguageServer, &context, true));
        rows.push(Row::action(
            ActionId::TypeScriptServerSettings,
            &context,
            true,
        ));
        self.open_choice_menu(rows, anchor, cx);
        self.server_memory.menu_generation = Some(self.menu_generation);
    }

    pub(crate) fn typescript_widget_click(
        &self,
        widget: Stateful<Div>,
        a: &ThemeAdapter,
    ) -> Stateful<Div> {
        let bounds = self.server_memory.bounds.clone();
        widget
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(actions::TypeScriptServerMenu), cx)
            })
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
            )
    }

    fn out_of_memory(&self) -> Option<&OutOfMemory> {
        self.server_memory
            .out_of_memory
            .as_ref()
            .filter(|notice| notice.epoch == self.lsp_epoch)
    }

    fn record_out_of_memory(&mut self, limit_mb: u32) {
        self.server_memory.out_of_memory = Some(OutOfMemory {
            epoch: self.lsp_epoch,
            limit_mb,
            error: None,
        });
    }

    pub(crate) fn receive_server_out_of_memory(
        &mut self,
        server: ServerId,
        limit_mb: u32,
        cx: &mut Context<Self>,
    ) {
        if self.lsp_status.server != Some(server) {
            return;
        }
        self.record_out_of_memory(limit_mb);
        if self.server_memory.physical_mb.is_none() && self.server_memory.override_mb.is_none() {
            let reading = cx.background_spawn(async { server_memory::physical_memory_mb() });
            cx.spawn(async move |this, cx| {
                let physical_mb = reading.await;
                let _ = this.update(cx, |this, cx| {
                    this.server_memory.physical_mb = Some(physical_mb);
                    if this.out_of_memory().is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn seed_server_out_of_memory(&mut self, limit_mb: u32, physical_mb: u64) {
        self.server_memory.override_mb = None;
        self.server_memory.physical_mb = Some(physical_mb);
        self.record_out_of_memory(limit_mb);
    }

    pub(crate) fn out_of_memory_message(&self) -> Option<String> {
        let limit_mb = self.out_of_memory()?.limit_mb;
        let limit = if limit_mb == 0 {
            "automatic limit".into()
        } else {
            format!("{limit_mb} MB")
        };
        Some(format!("TypeScript ran out of memory ({limit})"))
    }

    pub(crate) fn next_server_memory_limit(&self) -> Option<u32> {
        if self.server_memory.override_mb.is_some() {
            return None;
        }
        server_memory::next_limit(
            self.out_of_memory()?.limit_mb,
            self.server_memory.physical_mb?,
        )
    }

    pub(crate) fn write_memory_limit(
        &mut self,
        mb: u32,
        cx: &mut Context<Self>,
    ) -> Result<(), (&'static str, String)> {
        self.write_setting(
            |source| edit_number(source, "typescript.tsserver.maxMemory", Some(mb)),
            SettingWrite::ServerMemory,
            cx,
        )
    }

    pub(crate) fn restart_server_with_more_memory(&mut self, cx: &mut Context<Self>) {
        if !ActionId::RestartServerWithMoreMemory
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some(mb) = self.next_server_memory_limit() else {
            return;
        };
        match self.write_memory_limit(mb, cx) {
            Ok(()) => {
                self.restart_language_server(cx);
            }
            Err((summary, detail)) => {
                if let Some(notice) = &mut self.server_memory.out_of_memory {
                    notice.error = Some(format!("{summary}. {detail}"));
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn out_of_memory_tooltip(&self) -> Option<&str> {
        self.out_of_memory()?.error.as_deref()
    }

    pub(crate) fn out_of_memory_status(&self, a: &ThemeAdapter) -> Option<AnyElement> {
        let message = self.out_of_memory_message()?;
        let tint = a.theme.color.diag_error;
        let label = div()
            .id("language-server-status")
            .debug_selector(|| "typescript-out-of-memory".into())
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_2))
            .text_color(color(tint))
            .child(
                svg()
                    .path("icons/server-off.svg")
                    .text_color(color(tint))
                    .size(length(a.scales.metric.icon_sm)),
            )
            .child(message);
        let notice = div()
            .id("typescript-memory-notice")
            .pl(length(a.scales.space.step_1_5))
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_2))
            .child(self.typescript_widget_click(label, a))
            .children(self.out_of_memory_control(a));
        Some(if let Some(error) = self.out_of_memory_tooltip() {
            self.tooltips
                .anchor(
                    "typescript-memory-notice",
                    crate::state::tooltip::Content::Text(error.into()),
                    notice,
                    a,
                )
                .into_any_element()
        } else {
            notice.into_any_element()
        })
    }

    fn out_of_memory_control(&self, a: &ThemeAdapter) -> Option<AnyElement> {
        if let Some(mb) = self.next_server_memory_limit() {
            return Some(
                div()
                    .id("restart-server-with-more-memory")
                    .debug_selector(|| "restart-server-with-more-memory".into())
                    .px(length(a.scales.space.step_2))
                    .rounded(length(a.scales.radius.sm))
                    .bg(color(a.theme.color.fill_active))
                    .text_color(color(a.theme.color.text_primary))
                    .hover(|el| el.bg(color(a.theme.color.fill_hover)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|event, window, cx| {
                        if matches!(event, ClickEvent::Mouse(_) | ClickEvent::Touch(_)) {
                            window.dispatch_action(
                                Box::new(actions::RestartServerWithMoreMemory),
                                cx,
                            );
                        }
                    })
                    .child(format!("Restart with {mb} MB"))
                    .into_any_element(),
            );
        }
        let (selector, text) = if self.server_memory.override_mb.is_some() {
            (
                "typescript-memory-fixed",
                "Limit is fixed by FOGBOW_TSSERVER_MAX_MEMORY_MB",
            )
        } else if self.server_memory.physical_mb? == 0 {
            (
                "typescript-memory-unavailable",
                "Could not determine this Mac’s memory",
            )
        } else {
            (
                "typescript-memory-at-cap",
                "Already at the largest limit for this Mac",
            )
        };
        Some(
            div()
                .debug_selector(move || selector.into())
                .child(text)
                .when(selector == "typescript-memory-at-cap", |el| {
                    el.flex()
                        .items_center()
                        .gap(length(a.scales.space.step_2))
                        .child(
                            div()
                                .id("typescript-memory-settings")
                                .debug_selector(|| "typescript-memory-settings".into())
                                .text_color(color(a.theme.color.accent_fg))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(
                                        Box::new(actions::TypeScriptServerSettings),
                                        cx,
                                    )
                                })
                                .child("Settings…"),
                        )
                })
                .into_any_element(),
        )
    }
}
