use crate::{
    actions, specimen,
    state::{
        actions::{ActionContext, ActionId},
        focus::{FocusRegion, FocusState},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

pub struct Foundation {
    focus: FocusState,
    focus_handle: FocusHandle,
    specimen: bool,
    font_sample_recorded: bool,
}

impl Foundation {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut shell = Self {
            focus: FocusState::default(),
            focus_handle,
            specimen: false,
            font_sample_recorded: false,
        };
        shell.show_shell(cx);
        shell
    }

    pub fn show_shell(&mut self, cx: &mut Context<Self>) {
        self.specimen = false;
        cx.notify();
    }

    pub fn show_specimen(&mut self, cx: &mut Context<Self>) {
        self.specimen = true;
        cx.notify();
    }

    fn focus_region(&mut self, region: FocusRegion, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.set(region);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn action_context(&self) -> ActionContext {
        ActionContext::default()
    }
}

pub fn navigation_button(id: ActionId, adapter: &ThemeAdapter) -> Stateful<Div> {
    let icon = match id {
        ActionId::Back => "icons/arrow-left.svg",
        ActionId::Forward => "icons/arrow-right.svg",
        _ => unreachable!("only navigation actions have navigation buttons"),
    };
    div()
        .id(id.spec().title)
        .w(length(adapter.scales.metric.toolbar_button_width))
        .h(length(adapter.scales.metric.toolbar_button_height))
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(adapter.scales.radius.sm))
        .text_color(color(adapter.theme.color.text_disabled))
        .child(
            svg()
                .path(icon)
                .size(length(adapter.scales.metric.icon_sm))
                .text_color(color(adapter.theme.color.text_disabled)),
        )
}

impl Render for Foundation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = cx.global::<ThemeAdapter>();
        if self.specimen {
            if !self.font_sample_recorded {
                specimen::record_font_runs(a, window, cx);
                self.font_sample_recorded = true;
            }
            return specimen::render(a).into_any_element();
        }
        div()
            .id("app-shell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &actions::Quit, _, cx| {
                if actions::enabled(ActionId::Quit, &this.action_context(), cx) {
                    cx.quit();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(color(a.theme.color.surface_chrome))
            .text_color(color(a.theme.color.text_primary))
            .font_family(a.ui_family())
            .text_size(length(a.scales.typography.ui_md.size))
            .line_height(length(a.scales.typography.ui_md.line))
            .child(
                div()
                    .id("titlebar")
                    .flex()
                    .flex_shrink_0()
                    .h(length(a.scales.metric.titlebar_height))
                    .border_b(length(a.scales.border.hairline))
                    .border_color(color(a.theme.color.border_subtle))
                    // Preserve the native traffic-light cluster; align navigation to its system centre.
                    .pl(length(
                        a.scales.space.step_8 * 2.
                            + a.scales.space.step_2
                            + a.scales.border.hairline,
                    ))
                    .pt(length(a.scales.space.step_1))
                    .gap(length(a.scales.space.step_0_5))
                    .child(navigation_button(ActionId::Back, a))
                    .child(navigation_button(ActionId::Forward, a)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(length(a.scales.space.step_0))
                    .child(
                        div()
                            .id("stripe")
                            .flex_shrink_0()
                            .w(length(a.scales.metric.stripe_width))
                            .border_r(length(a.scales.border.hairline))
                            .border_color(color(a.theme.color.border_subtle)),
                    )
                    .child(
                        div()
                            .id("project-region")
                            .flex_shrink_0()
                            .w(length(a.scales.metric.tree_width_default))
                            .min_w(length(a.scales.metric.tree_width_min))
                            .border_r(length(a.scales.border.hairline))
                            .border_color(color(a.theme.color.border_subtle))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_region(FocusRegion::Tree, window, cx)
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id("editor-column")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(length(a.scales.space.step_0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_region(FocusRegion::Editor, window, cx)
                                }),
                            )
                            .child(
                                div()
                                    .id("tabstrip")
                                    .flex_shrink_0()
                                    .h(length(a.scales.metric.tabstrip_height))
                                    .border_b(length(a.scales.border.hairline))
                                    .border_color(color(a.theme.color.border_subtle)),
                            )
                            .child(
                                div()
                                    .id("editor-region")
                                    .flex_1()
                                    .bg(color(a.theme.color.surface_editor)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("statusbar")
                    .flex_shrink_0()
                    .h(length(a.scales.metric.statusbar_height))
                    .border_t(length(a.scales.border.hairline))
                    .border_color(color(a.theme.color.border_subtle)),
            )
            .into_any_element()
    }
}
