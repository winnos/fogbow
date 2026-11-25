use crate::{
    run_scenes::SceneTerminal,
    state::dock::{TOOL_WINDOWS, ToolWindowId},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

pub(crate) fn panel(
    id: ToolWindowId,
    terminal_scene: Option<&SceneTerminal>,
    a: &ThemeAdapter,
) -> AnyElement {
    if id == ToolWindowId::Terminal
        && let Some(scene) = terminal_scene
    {
        return terminal_panel(scene, a).into_any_element();
    }
    match id {
        ToolWindowId::Terminal | ToolWindowId::Run => {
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
    }
}

fn terminal_panel(scene: &SceneTerminal, a: &ThemeAdapter) -> impl IntoElement {
    let c = &a.theme.color;
    let s = &a.scales;
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(length(s.space.step_0))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .h(length(s.metric.dock_tabstrip_height))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .bg(color(c.surface_chrome))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(length(s.metric.dock_tab_padding_x))
                        .bg(color(c.fill_active))
                        .text_color(color(c.text_primary))
                        .child("zsh"),
                ),
        )
        .when(scene.untrusted, |panel| {
            panel.child(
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
                    .child("Untrusted folder · shell only"),
            )
        })
        .child(scene.grid.view(a, |_, _| {}))
}
