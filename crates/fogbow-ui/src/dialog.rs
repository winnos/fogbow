//! The single in-window modal shell.
use crate::{
    state::dialog::{Choice, Dialog, Kind},
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use std::rc::Rc;
pub(crate) fn action_button(
    id: impl Into<ElementId>,
    primary: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(id)
        .relative()
        .h(length(s.metric.button_height))
        .min_w(length(s.metric.button_min_width))
        .px(length(s.space.step_3))
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(s.radius.md))
        .bg(color(if primary {
            c.accent_base
        } else {
            c.fill_active
        }))
        .text_color(color(if primary {
            c.text_on_accent
        } else {
            c.text_primary
        }))
        .font_weight(weight(&s.typography.ui_md_strong))
}

pub fn render(
    dialog: &Dialog,
    a: &ThemeAdapter,
    content: Option<AnyElement>,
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
            action_button(("dialog-button", index), button.primary, a)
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
                .when(dialog.is_trust(), |el| {
                    el.px(length(s.space.step_5 - a.theme.shadow.dialog.ring.width))
                })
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
                                .debug_selector(|| "dialog-glyph".into())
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
                            .debug_selector(|| "dialog-path".into())
                            .when(!dialog.is_trust(), |el| {
                                el.pl(length(s.metric.icon_lg + s.space.step_2))
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .font_family(a.code_family())
                            .text_size(length(s.typography.code_sm.size))
                            .line_height(length(s.typography.code_sm.line))
                            .text_color(color(c.text_muted))
                            .child(
                                div().debug_selector(|| "dialog-path-text".into()).child(
                                    display_path(
                                        &path,
                                        std::env::var_os("HOME")
                                            .as_deref()
                                            .map(std::path::Path::new),
                                    ),
                                ),
                            ),
                    )
                })
                .when(!dialog.body.is_empty(), |el| {
                    el.child(
                        div()
                            .debug_selector(|| "dialog-body".into())
                            .when(!dialog.is_trust(), |el| {
                                el.pl(length(s.metric.icon_lg + s.space.step_2))
                            })
                            .flex()
                            .flex_col()
                            .gap(length(s.space.step_2))
                            .text_color(color(c.text_secondary))
                            .children(dialog.body.split("\n\n").enumerate().map(
                                |(index, paragraph)| {
                                    div()
                                        .debug_selector(move || format!("dialog-paragraph-{index}"))
                                        .child(
                                            StyledText::new(paragraph.to_owned())
                                                .with_runs(body_runs(paragraph, a)),
                                        )
                                },
                            )),
                    )
                })
                .when(
                    matches!(dialog.kind, Kind::SafeDelete { checkbox: true, .. }),
                    |el| {
                        let checked = matches!(
                            dialog.kind,
                            Kind::SafeDelete {
                                text_occurrences: true,
                                ..
                            }
                        );
                        let checkbox_focused = dialog.focused == dialog.buttons.len();
                        el.child(
                            div()
                                .id("safe-delete-text-occurrences")
                                .debug_selector(|| "safe-delete-text-occurrences".into())
                                .h(length(s.metric.button_height))
                                .px(length(s.space.step_2))
                                .flex()
                                .items_center()
                                .gap(length(s.space.step_2))
                                .rounded(length(s.radius.sm))
                                .border(length(s.border.focus))
                                .border_color(color(if checkbox_focused {
                                    c.focus_ring
                                } else {
                                    c.surface_overlay
                                }))
                                .child(crate::commit_panel::checkbox(
                                    "safe-delete-checkbox",
                                    if checked {
                                        crate::commit_panel::Check::On
                                    } else {
                                        crate::commit_panel::Check::Off
                                    },
                                    true,
                                    a,
                                ))
                                .child("Search in comments and strings")
                                .on_click(move |_, window, cx| {
                                    choose(Choice::ToggleTextOccurrences, window, cx)
                                }),
                        )
                    },
                )
                .children(content)
                .when(
                    matches!(dialog.kind, Kind::SafeDelete { .. }) && crate::measurement::enabled(),
                    |el| {
                        el.child(
                            canvas(
                                |_, _, _| (),
                                |_, _, _, _| {
                                    let at = crate::measurement::now();
                                    crate::measurement::record(|m| {
                                        if let Some(safe_delete) = &mut m.safe_delete {
                                            safe_delete.paint_modal(at);
                                        }
                                    });
                                },
                            )
                            .absolute()
                            .size_full(),
                        )
                    },
                )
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

fn display_path(path: &str, home: Option<&std::path::Path>) -> String {
    home.and_then(|home| std::path::Path::new(path).strip_prefix(home).ok())
        .map(|relative| {
            if relative.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", relative.display())
            }
        })
        .unwrap_or_else(|| path.into())
}
fn body_runs(text: &str, a: &ThemeAdapter) -> Vec<TextRun> {
    let normal = |len, code| TextRun {
        len,
        font: a.font(code, &a.scales.typography.ui_md, false),
        color: color(a.theme.color.text_secondary),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if let Some(start) = text.find("node_modules") {
        vec![
            normal(start, false),
            normal("node_modules".len(), true),
            normal(text.len() - start - "node_modules".len(), false),
        ]
    } else {
        vec![normal(text.len(), false)]
    }
}
#[cfg(test)]
mod tests {
    use super::{body_runs, display_path};
    use crate::{
        input::tests::setup,
        state::{dialog::Dialog, theme::Appearance},
        theme_adapter::{ThemeAdapter, length},
    };
    use gpui::TestAppContext;
    #[test]
    fn home_path_is_abbreviated_only_at_a_component_boundary() {
        let home = std::path::Path::new("/Users/test");
        assert_eq!(
            display_path("/Users/test/projects/ts-sample", Some(home)),
            "~/projects/ts-sample"
        );
        assert_eq!(
            display_path("/Users/test-other/a", Some(home)),
            "/Users/test-other/a"
        );
    }
    #[test]
    fn node_modules_uses_code_font_in_trust_body() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let text = "folder (node_modules) to show errors";
        let runs = body_runs(text, &a);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[1].len, "node_modules".len());
        assert_eq!(runs[1].font.family, a.code_family());
    }
    #[gpui::test]
    fn trust_body_aligns_with_glyph_and_long_path_stays_on_one_line(cx: &mut TestAppContext) {
        let (_temp, owner, mut v) = setup(cx, b"x");
        owner.update(&mut v, |view, cx| {
            view.dialog = Some(Dialog::trust(format!(
                "/Users/test/{}/ts-sample",
                "long-directory/".repeat(20)
            )));
            cx.notify();
        });
        v.run_until_parked();
        let panel = v.debug_bounds("modal-panel").unwrap();
        let body = v.debug_bounds("dialog-body").unwrap();
        let paragraph = v.debug_bounds("dialog-paragraph-0").unwrap();
        let glyph = v.debug_bounds("dialog-glyph").unwrap();
        assert_eq!(glyph.origin.x - panel.origin.x, length(20.));
        assert_eq!(paragraph.origin.x, glyph.origin.x);
        let path_text = v.debug_bounds("dialog-path-text").unwrap();
        assert_eq!(path_text.origin.x, glyph.origin.x);
        let path = v.debug_bounds("dialog-path").unwrap();
        assert_eq!(path.size.height, length(18.));
        assert!(body.right() <= panel.right());
        owner.read_with(&v, |view, cx| {
            let element = super::render(
                view.dialog.as_ref().unwrap(),
                cx.global::<ThemeAdapter>(),
                None,
                |_, _, _| {},
            );
            drop(element);
        });
    }
}
