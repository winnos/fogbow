use gpui::{prelude::*, *};

use crate::{
    dock_panels::empty_panel,
    foundation::Foundation,
    run_panel::{run_url_label, status_dot},
    state::{
        actions::ActionId,
        dock::ToolWindowId,
        runs::{Kind, Run, RunId, State},
        services::{self, Row, Selection},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
pub(crate) struct Panel {
    pub selection: Selection,
    scroll: ScrollHandle,
}

impl Foundation {
    pub(crate) fn selected_service(&self) -> Option<&Run> {
        self.services.selection.current(&self.runs.model)
    }

    pub(crate) fn services_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.tool_window_focused(ToolWindowId::Services)
            || event.keystroke.modifiers != Modifiers::default()
        {
            return false;
        }
        let next = match event.keystroke.key.as_str() {
            "up" => false,
            "down" => true,
            _ => return false,
        };
        if let Some(index) = self.services.selection.step(&self.runs.model, next) {
            self.services.scroll.scroll_to_item(index);
            cx.notify();
        }
        true
    }

    pub(crate) fn services_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(selected) = self.selected_service() else {
            return empty_panel(ToolWindowId::Services, a);
        };
        let c = &a.theme.color;
        let s = &a.scales;
        let rows = services::rows(&self.runs.model).map(|row| match row {
            Row::Group(kind) => group_header(kind, a).into_any_element(),
            Row::Run(run) => self.service_row(run, selected.id, a, cx).into_any_element(),
        });
        div()
            .debug_selector(|| "services-panel".into())
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .id("services-list")
                    .flex()
                    .flex_col()
                    .w(length(s.metric.services_list_width))
                    .max_w_full()
                    .flex_shrink_0()
                    .min_h(length(s.space.step_0))
                    .overflow_y_scroll()
                    .track_scroll(&self.services.scroll)
                    .bg(color(c.surface_chrome))
                    .border_r(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .p(length(s.space.step_1_5))
                    .children(rows),
            )
            .child(
                div()
                    .debug_selector({
                        let id = selected.id;
                        move || format!("services-console-{}", id.0)
                    })
                    .flex()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .min_h(length(s.space.step_0))
                    .child(
                        self.runs.consoles[&selected.id]
                            .grid
                            .view(a, None, |_, _| {}),
                    ),
            )
            .into_any_element()
    }

    fn service_row(
        &self,
        run: &Run,
        selected: RunId,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let id = run.id;
        let status = match &run.state {
            State::Running => "Running".into(),
            State::Failed(_) => "Failed".into(),
            state => state.header(run.started, run.started),
        };
        div()
            .id(("service-row", id.0))
            .debug_selector(move || format!("service-row-{}", id.0))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .text_color(color(c.text_primary))
            .cursor_pointer()
            .when(id == selected, |el| el.bg(color(c.editor_selection)))
            .when(id != selected, |el| {
                el.hover(|style| style.bg(color(c.fill_hover)))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.services.selection.select(id);
                this.focus_tool_window(ToolWindowId::Services, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(length(s.metric.tree_row_height))
                    .gap(length(s.space.step_1))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .items_center()
                            .gap(length(s.space.step_1_5))
                            .child(div().truncate().child(run.label.clone()))
                            .child(status_dot(run, a))
                            .child(div().flex_shrink_0().child(status)),
                    )
                    .child(self.service_control(run, ActionId::Stop, a, cx))
                    .child(self.service_control(run, ActionId::Rerun, a, cx))
                    .when(run.url.is_some(), |el| {
                        el.child(self.service_control(run, ActionId::OpenInBrowser, a, cx))
                            .child(self.service_control(run, ActionId::DebugInBrowser, a, cx))
                    }),
            )
            .when_some(run.url.as_deref(), |el, url| {
                el.child(run_url_label(url, a).pb(length(s.space.step_1_5)))
            })
    }

    fn service_control(
        &self,
        run: &Run,
        action: ActionId,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let reason = if action == ActionId::DebugInBrowser {
            self.debug_start_disabled_reason()
        } else {
            None
        };
        let (name, icon, enabled) = match action {
            ActionId::Stop => ("stop", "icons/square.svg", run.state.can_stop()),
            ActionId::Rerun => ("rerun", "icons/refresh-cw.svg", self.run_can_rerun(run)),
            ActionId::OpenInBrowser => ("open-in-browser", "icons/globe.svg", run.url.is_some()),
            ActionId::DebugInBrowser => (
                "debug-in-browser",
                "icons/bug.svg",
                run.url.is_some() && reason.is_none(),
            ),
            _ => unreachable!(),
        };
        let id = run.id;
        let target = format!("service-{name}-{}", id.0);
        let s = &a.scales;
        let c = &a.theme.color;
        let tint = color(if enabled {
            c.text_secondary
        } else {
            c.text_disabled
        });
        self.tooltips.anchor(
            &target,
            reason.map_or(Content::Action(action), |reason| {
                Content::Text(reason.into())
            }),
            div()
                .id((name, id.0))
                .debug_selector({
                    let target = target.clone();
                    move || target.clone()
                })
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(length(s.metric.tree_row_height))
                .rounded(length(s.radius.sm))
                .child(
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_sm))
                        .text_color(tint),
                )
                .when(enabled, |el| {
                    el.hover(|style| style.bg(color(c.fill_hover)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.services.selection.select(id);
                            this.focus_tool_window(ToolWindowId::Services, window, cx);
                            match action {
                                ActionId::Stop => this.stop_run(id, cx),
                                ActionId::Rerun => this.rerun(id, cx),
                                ActionId::OpenInBrowser => this.open_run_url(id, cx),
                                ActionId::DebugInBrowser => this.debug_run_url(id, window, cx),
                                _ => unreachable!(),
                            }
                        }))
                }),
            a,
        )
    }
}

fn group_header(kind: Kind, a: &ThemeAdapter) -> Div {
    let (label, icon) = match kind {
        Kind::Script => ("npm scripts", "icons/package.svg"),
        Kind::Command => ("Commands", "icons/square-terminal.svg"),
    };
    let s = &a.scales;
    let tint = color(a.theme.color.text_secondary);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(length(s.metric.tree_row_height))
        .px(length(s.space.step_2))
        .gap(length(s.space.step_1_5))
        .text_color(tint)
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            svg()
                .path(icon)
                .size(length(s.metric.icon_sm))
                .text_color(tint),
        )
        .child(label)
}
