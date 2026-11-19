//! The single in-window modal shell.
use crate::{
    state::dialog::{Choice, Dialog},
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use std::rc::Rc;
pub fn render(
    dialog: &Dialog,
    a: &ThemeAdapter,
    choose: impl Fn(Choice, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let choose = Rc::new(choose);
    let s = &a.scales;
    let c = &a.theme.color;
    let buttons = dialog
        .buttons
        .iter()
        .enumerate()
        .map(|(index, button)| {
            let choice = button.choice;
            let choose = choose.clone();
            div()
                .id(("dialog-button", index))
                .relative()
                .h(length(s.metric.button_height))
                .min_w(length(s.metric.button_min_width))
                .px(length(s.space.step_3))
                .flex()
                .items_center()
                .justify_center()
                .rounded(length(s.radius.md))
                .bg(color(if button.primary {
                    c.accent_base
                } else {
                    c.fill_active
                }))
                .text_color(color(if button.primary {
                    c.text_on_accent
                } else {
                    c.text_primary
                }))
                .font_weight(weight(&s.typography.ui_md_strong))
                .when(index == dialog.focused, |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset(length(-s.border.focus_offset - s.border.focus))
                            .rounded(length(s.radius.md + s.border.focus_offset + s.border.focus))
                            .border(length(s.border.focus))
                            .border_color(color(c.focus_ring)),
                    )
                })
                .on_click(move |_, window, cx| choose(choice, window, cx))
                .child(button.title)
        })
        .collect::<Vec<_>>();
    div()
        .id("modal-scrim")
        .absolute()
        .inset(length(s.space.step_0))
        .size_full()
        .occlude()
        .bg(color(c.surface_scrim))
        .flex()
        .justify_center()
        .child(
            div()
                .id("modal-panel")
                .debug_selector(|| "modal-panel".into())
                .absolute()
                .top(relative(s.metric.dialog_top_fraction))
                .w(length(s.metric.dialog_width))
                .p(length(s.space.step_5))
                .pb(length(s.space.step_4))
                .bg(color(c.surface_overlay))
                .rounded(length(s.radius.lg))
                .shadow(shadow(a.theme.shadow.dialog))
                .border(length(a.theme.shadow.dialog.ring.width))
                .border_color(color(a.theme.shadow.dialog.ring.color))
                .flex()
                .flex_col()
                .gap(length(s.space.step_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(length(s.space.step_2))
                        .child(
                            svg()
                                .path(dialog.glyph)
                                .size(length(s.metric.icon_lg))
                                .flex_shrink_0()
                                .text_color(color(if dialog.is_conflict() {
                                    c.diag_warning
                                } else {
                                    c.accent_fg
                                })),
                        )
                        .child(
                            div()
                                .text_size(length(s.typography.ui_lg.size))
                                .line_height(length(s.typography.ui_lg.line))
                                .child(dialog.title.clone()),
                        ),
                )
                .when_some(dialog.path.clone(), |el, path| {
                    el.child(
                        div()
                            .pl(length(s.metric.icon_lg + s.space.step_2))
                            .font_family(a.code_family())
                            .text_size(length(s.typography.code_sm.size))
                            .line_height(length(s.typography.code_sm.line))
                            .text_color(color(c.text_muted))
                            .child(path),
                    )
                })
                .when(!dialog.body.is_empty(), |el| {
                    el.child(
                        div()
                            .pl(length(s.metric.icon_lg + s.space.step_2))
                            .flex()
                            .flex_col()
                            .gap(length(s.space.step_2))
                            .text_color(color(c.text_secondary))
                            .children(
                                dialog
                                    .body
                                    .split("\n\n")
                                    .map(|paragraph| div().child(paragraph.to_owned())),
                            ),
                    )
                })
                .child(
                    div()
                        .mt(length(s.space.step_2))
                        .flex()
                        .justify_end()
                        .gap(length(s.space.step_2))
                        .children(buttons),
                ),
        )
        .into_any_element()
}
