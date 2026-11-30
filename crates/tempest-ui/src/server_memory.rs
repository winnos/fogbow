use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::Environment,
        menu::Row,
        server_memory::{self, Readout},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
use tempest_lsp::lifecycle::{ServerId, State};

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
}

pub(crate) struct Host {
    pub(crate) override_mb: Option<u32>,
    pub(crate) running_limit_mb: Option<u32>,
    pub(crate) frozen: Option<bool>,
    reading: Option<Reading>,
    bounds: Rc<Cell<Rect>>,
    menu_generation: Option<usize>,
    out_of_memory: Option<OutOfMemory>,
}

impl Host {
    pub(crate) fn new() -> Self {
        let value = std::env::var("TEMPEST_TSSERVER_MAX_MEMORY_MB").ok();
        Self {
            override_mb: server_memory::env_override(value.as_deref()),
            running_limit_mb: None,
            frozen: None,
            reading: None,
            bounds: Rc::default(),
            menu_generation: None,
            out_of_memory: None,
        }
    }
}

impl Foundation {
    pub(crate) fn session_environment(&self) -> Environment {
        let mut environment = self.lsp_environment.clone();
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

    pub(crate) fn toggle_typescript_server_menu(&mut self, cx: &mut Context<Self>) {
        let context = self.action_context();
        let anchor = self.server_memory.bounds.get();
        if anchor.width <= 0. || context.dialog_open || !context.has_project {
            return;
        }
        if self.menu.is_some() && self.server_memory.menu_generation == Some(self.menu_generation) {
            self.dismiss_menu(cx);
            return;
        }
        self.commit_composition();
        self.open_choice_menu(
            vec![Row::action(ActionId::RestartLanguageServer, &context, true)],
            anchor,
            cx,
        );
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

    pub(crate) fn receive_server_out_of_memory(&mut self, server: ServerId, limit_mb: u32) {
        if self.lsp_status.server == Some(server) {
            self.server_memory.out_of_memory = Some(OutOfMemory {
                epoch: self.lsp_epoch,
                limit_mb,
            });
        }
    }

    pub(crate) fn out_of_memory_message(&self) -> Option<String> {
        let notice = self
            .server_memory
            .out_of_memory
            .as_ref()
            .filter(|notice| notice.epoch == self.lsp_epoch)?;
        let limit = if notice.limit_mb == 0 {
            "automatic limit".into()
        } else {
            format!("{} MB", notice.limit_mb)
        };
        Some(format!("TypeScript ran out of memory ({limit})"))
    }

    pub(crate) fn out_of_memory_status(&self, a: &ThemeAdapter) -> Option<AnyElement> {
        let message = self.out_of_memory_message()?;
        let tint = a.theme.color.diag_error;
        let label = div()
            .id("language-server-status")
            .debug_selector(|| "typescript-out-of-memory".into())
            .pl(length(a.scales.space.step_1_5))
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
        Some(self.typescript_widget_click(label, a).into_any_element())
    }
}
