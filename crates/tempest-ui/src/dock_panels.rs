use crate::{
    foundation::Foundation,
    state::dock::{TOOL_WINDOWS, ToolWindowId},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

pub(crate) fn empty_panel(id: ToolWindowId, a: &ThemeAdapter) -> AnyElement {
    let spec = TOOL_WINDOWS.iter().find(|spec| spec.id == id).unwrap();
    div()
        .debug_selector(|| "dock-empty".into())
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .text_color(color(a.theme.color.text_muted))
        .child(spec.empty)
        .into_any_element()
}

pub(crate) fn terminal_notice(a: &ThemeAdapter) -> impl IntoElement {
    let c = &a.theme.color;
    let s = &a.scales;
    div()
        .debug_selector(|| "terminal-untrusted".into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(length(s.metric.dock_tabstrip_height))
        .px(length(s.metric.dock_tab_padding_x))
        .gap(length(s.space.step_2))
        .border_b(length(s.border.hairline))
        .border_color(color(c.border_subtle))
        .bg(color(c.surface_chrome))
        .text_color(color(c.text_secondary))
        .child(
            svg()
                .path("icons/shield-exclamation-point.svg")
                .size(length(s.metric.icon_sm))
                .text_color(color(c.diag_warning)),
        )
        .child("Untrusted folder · shell only")
}

pub(crate) fn panel(
    view: &Foundation,
    id: ToolWindowId,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> AnyElement {
    match id {
        ToolWindowId::Terminal => view.terminal_view(a, cx),
        ToolWindowId::Run => view.run_view(a, cx),
        ToolWindowId::NpmScripts => view.npm_scripts_view(a, cx),
        ToolWindowId::Services => view.services_view(a, cx),
    }
}

pub(crate) fn header_control(
    id: &'static str,
    title: &'static str,
    icon: &'static str,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let c = &a.theme.color;
    let s = &a.scales;
    let tint = color(if enabled {
        c.text_secondary
    } else {
        c.text_disabled
    });
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(length(s.metric.toolbar_button_height))
        .px(length(s.space.step_2))
        .gap(length(s.space.step_1))
        .rounded(length(s.radius.sm))
        .text_color(tint)
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
                .cursor_pointer()
        })
        .child(
            svg()
                .path(icon)
                .size(length(s.metric.icon_sm))
                .text_color(tint),
        )
        .child(title)
}
