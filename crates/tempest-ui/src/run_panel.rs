use std::time::{Duration, Instant};

use gpui::{prelude::*, *};
use tempest_process::ExitStatus;

use crate::{
    actions,
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        run_configs::Selection,
        runs::{Run, State},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

impl Foundation {
    pub(crate) fn action_run(&self) -> Option<&Run> {
        if self.dock.showing(ToolWindowId::Services)
            && (!self.dock.showing(ToolWindowId::Run)
                || self.dock.last_run_window() == Some(ToolWindowId::Services))
        {
            self.selected_service()
        } else {
            self.runs.model.current()
        }
    }

    pub(crate) fn run_can_rerun(&self, run: &Run) -> bool {
        !run.console_only
            && run.state != State::Stopping
            && (self.can_start_run() || self.runs.scene.is_some())
    }

    fn run_controls_context(&self, run: Option<&Run>, context: &mut ActionContext) {
        context.run_can_stop = run.is_some_and(|run| run.state.can_stop());
        context.run_can_stop &= !run.is_some_and(|run| run.console_only);
        context.run_has_url = run.is_some_and(|run| run.url.is_some());
        context.run_can_rerun = run.is_some_and(|run| self.run_can_rerun(run));
        context.run_can_debug_url = self.debug_start_disabled_reason().is_none();
    }

    pub(crate) fn run_action_context(&self, context: &mut ActionContext) {
        self.run_controls_context(self.action_run(), context);
        context.can_run_selected = self.can_start_run()
            && self.run_config_error.is_none()
            && self.run_configs.selected().is_some();
        context.temporary_selected = self.run_configs.load_error.is_none()
            && matches!(self.run_configs.selected, Some(Selection::Temporary(_)))
            && self.run_configs.selected().is_some();
        context.temporary_selected &= !self.watcher_console_focused();
        self.run_file_action_context(context);
        self.install_action_context(context);
    }

    pub(crate) fn register_run_actions(
        &self,
        node: Stateful<Div>,
        context: &ActionContext,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        node.when(
            ActionId::RunConfigurations
                .spec()
                .enabled(context, self.can_edit_configurations()),
            |node| {
                node.on_action(cx.listener(|this, _: &actions::RunConfigurations, _, cx| {
                    this.toggle_run_menu(cx);
                }))
            },
        )
        .when(
            ActionId::RunSelected.spec().enabled(context, true),
            |node| {
                node.on_action(cx.listener(|this, _: &actions::RunSelected, window, cx| {
                    this.run_selected(window, cx);
                }))
            },
        )
        .when(
            ActionId::SaveConfiguration
                .spec()
                .enabled(context, self.can_edit_configurations()),
            |node| {
                node.on_action(cx.listener(|this, _: &actions::SaveConfiguration, _, cx| {
                    this.save_selected_configuration(cx);
                }))
            },
        )
        .when(ActionId::Stop.spec().enabled(context, true), |node| {
            node.on_action(cx.listener(|this, _: &actions::Stop, _, cx| {
                if let Some(run) = this.action_run() {
                    this.stop_run(run.id, cx);
                }
            }))
        })
        .when(ActionId::Rerun.spec().enabled(context, true), |node| {
            node.on_action(cx.listener(|this, _: &actions::Rerun, _, cx| {
                if let Some(run) = this.action_run() {
                    this.rerun(run.id, cx);
                }
            }))
        })
        .when(
            ActionId::OpenInBrowser.spec().enabled(context, true),
            |node| {
                node.on_action(cx.listener(|this, _: &actions::OpenInBrowser, _, cx| {
                    if let Some(run) = this.action_run() {
                        this.open_run_url(run.id, cx);
                    }
                }))
            },
        )
        .when(
            ActionId::DebugInBrowser.spec().enabled(context, true),
            |node| {
                node.on_action(
                    cx.listener(|this, _: &actions::DebugInBrowser, window, cx| {
                        if let Some(run) = this.action_run() {
                            this.debug_run_url(run.id, window, cx);
                        }
                    }),
                )
            },
        )
        .map(|node| crate::run_typescript::register_run_file_actions(node, context, cx))
        .map(|node| crate::install_notice::register(node, context, cx))
    }

    pub(crate) fn sync_run_header_timer(&mut self, cx: &mut Context<Self>) {
        let ticking = self.dock.showing(ToolWindowId::Run)
            && self.runs.scene.is_none()
            && self
                .runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Running);
        if !ticking {
            self.runs.header_timer = None;
        } else if self.runs.header_timer.is_none() {
            let executor = cx.background_executor().clone();
            self.runs.header_timer = Some(cx.spawn(async move |view, cx| {
                loop {
                    executor.timer(Duration::from_secs(1)).await;
                    if view.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    pub(crate) fn run_clock(&self, cx: &App) -> Instant {
        self.runs
            .scene
            .map_or_else(|| cx.background_executor().now(), |(_, now)| now)
    }

    pub(crate) fn cycle_run_tab(&mut self, next: bool, cx: &mut Context<Self>) {
        let entries = self.runs.model.entries();
        if entries.len() > 1
            && let Some(current) = self.runs.model.current()
            && let Some(index) = entries.iter().position(|run| run.id == current.id)
        {
            let index = if next {
                (index + 1) % entries.len()
            } else {
                (index + entries.len() - 1) % entries.len()
            };
            self.runs.model.activate(entries[index].id);
            cx.notify();
        }
    }

    pub(crate) fn run_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(run) = self.runs.model.current() else {
            return empty_panel(ToolWindowId::Run, a);
        };
        let c = &a.theme.color;
        let s = &a.scales;
        let now = self.run_clock(cx);
        let mut context = self.action_context();
        self.run_controls_context(Some(run), &mut context);
        let run_id = run.id;
        let tabs = self.runs.model.entries().iter().map(|entry| {
            let id = entry.id;
            let ended = !matches!(
                entry.state,
                State::Starting | State::Running | State::Stopping
            );
            div()
                .id(("run-tab", id.0))
                .debug_selector(move || format!("run-tab-{}", id.0))
                .flex()
                .flex_shrink_0()
                .h_full()
                .items_center()
                .gap(length(s.space.step_1_5))
                .px(length(s.metric.dock_tab_padding_x))
                .text_color(color(c.text_secondary))
                .when(id == run.id, |el| {
                    el.bg(color(c.fill_active))
                        .text_color(color(c.text_primary))
                })
                .when(id != run.id, |el| {
                    el.hover(|style| style.bg(color(c.fill_hover)))
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.runs.model.activate(id);
                    cx.notify();
                }))
                .child(
                    div()
                        .max_w(length(s.metric.tab_max_width))
                        .truncate()
                        .child(entry.label.clone()),
                )
                .when(ended, |el| {
                    el.child(status_dot(entry, a)).child(
                        div()
                            .max_w(length(s.metric.tab_max_width))
                            .truncate()
                            .child(match &entry.state {
                                State::Failed(_) => "Failed".into(),
                                state => state.header(entry.started, now),
                            }),
                    )
                })
                .child(
                    div()
                        .id(("run-close", id.0))
                        .debug_selector(move || format!("run-close-{}", id.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(length(s.metric.tab_close_box))
                        .rounded(length(s.radius.sm))
                        .hover(|style| style.bg(color(c.fill_hover)))
                        .child(
                            svg()
                                .path("icons/x.svg")
                                .size(length(s.metric.icon_sm))
                                .text_color(color(c.text_secondary)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_run(id, cx);
                        })),
                )
        });
        let control = |id, title, icon, action: ActionId| {
            let enabled = action.spec().enabled(&context, true);
            let tooltip = if action == ActionId::DebugInBrowser {
                self.debug_start_disabled_reason()
                    .map_or(Content::Action(action), |reason| {
                        Content::Text(reason.into())
                    })
            } else {
                Content::Action(action)
            };
            self.tooltips.anchor(
                id,
                tooltip,
                header_control(id, title, icon, enabled, a).when(enabled, |el| {
                    el.on_click(cx.listener(move |this, _, window, cx| match action {
                        ActionId::Stop => this.stop_run(run_id, cx),
                        ActionId::Rerun => this.rerun(run_id, cx),
                        ActionId::OpenInBrowser => this.open_run_url(run_id, cx),
                        ActionId::DebugInBrowser => this.debug_run_url(run_id, window, cx),
                        _ => unreachable!("Run panel control"),
                    }))
                }),
                a,
            )
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .id("run-subtabs")
                    .flex()
                    .flex_shrink_0()
                    .h(length(s.metric.dock_tabstrip_height))
                    .overflow_x_scroll()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .bg(color(c.surface_chrome))
                    .children(tabs),
            )
            .child(
                div()
                    .debug_selector(|| "run-header".into())
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h(length(s.metric.run_header_height))
                    .px(length(s.metric.dock_tab_padding_x))
                    .gap(length(s.space.step_1_5))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .bg(color(c.surface_chrome))
                    .text_color(color(c.text_primary))
                    .child(status_dot(run, a))
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(run.state.header(run.started, now)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .flex()
                            .gap(length(s.space.step_1_5))
                            .when_some(run.url.as_ref(), |el, url| {
                                el.child(run_url_label(url, a).debug_selector(|| "run-url".into()))
                            })
                            .when(run.used_fallback, |el| {
                                el.child(
                                    div()
                                        .debug_selector(|| "run-path-fallback".into())
                                        .truncate()
                                        .text_color(color(c.diag_warning))
                                        .child(
                                            "Could not read your shell PATH; using the system PATH",
                                        ),
                                )
                            }),
                    )
                    .child(control(
                        "run-stop",
                        "Stop",
                        "icons/square.svg",
                        ActionId::Stop,
                    ))
                    .child(control(
                        "run-rerun",
                        "Rerun",
                        "icons/refresh-cw.svg",
                        ActionId::Rerun,
                    ))
                    .when(run.url.is_some(), |el| {
                        el.child(control(
                            "run-open-in-browser",
                            "Open in Browser",
                            "icons/globe.svg",
                            ActionId::OpenInBrowser,
                        ))
                        .child(control(
                            "run-debug-in-browser",
                            "Debug in Browser",
                            "icons/bug.svg",
                            ActionId::DebugInBrowser,
                        ))
                    }),
            )
            .child(self.runs.consoles[&run.id].grid.view(a, None, |_, _| {}))
            .into_any_element()
    }
}

pub(crate) fn run_url_label(url: &str, a: &ThemeAdapter) -> Div {
    div()
        .min_w(length(a.scales.space.step_0))
        .truncate()
        .font_family(a.code_family())
        .text_color(color(a.theme.color.text_secondary))
        .child(crate::state::label::single_line(url))
}

pub(crate) fn status_dot(run: &Run, a: &ThemeAdapter) -> Div {
    let c = &a.theme.color;
    let tint = match run.state {
        State::Starting | State::Running | State::Stopping => c.status_busy,
        State::Exited(ExitStatus::Code(0)) => c.status_ready,
        State::Exited(_) | State::Failed(_) => c.diag_error,
        State::Stopped => c.text_secondary,
    };
    div()
        .size(length(a.scales.metric.status_dot))
        .flex_shrink_0()
        .rounded(length(a.scales.radius.full))
        .bg(color(tint))
}

impl Foundation {
    pub(crate) fn watcher_console_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Run)
            && self.action_run().is_some_and(|run| run.console_only)
    }
}
