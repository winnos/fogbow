//! Diagnostic composition of the actual Squall presentation primitives.
use crate::{
    assets::ICON_NAMES,
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};

pub const VIETNAMESE_SAMPLE: &str = "Phiên đã hết hạn sẽ bị xoá khỏi bộ nhớ đệm";

pub fn record_font_runs(a: &ThemeAdapter, window: &Window, cx: &App) {
    for (code, italic, strong) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let style = if strong {
            &a.scales.typography.ui_md_strong
        } else {
            &a.scales.typography.code_md
        };
        let font = a.font(code, style, italic);
        let line = window.text_system().shape_line(
            VIETNAMESE_SAMPLE.into(),
            length(style.size),
            &[TextRun {
                len: VIETNAMESE_SAMPLE.len(),
                font: font.clone(),
                color: color(a.theme.color.text_primary),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        eprintln!(
            "tempest-specimen-font requested={font:?} runs={:?}",
            line.runs
                .iter()
                .map(|run| cx.text_system().get_font_for_id(run.font_id))
                .collect::<Vec<_>>()
        );
    }
}

fn heading(label: &str, a: &ThemeAdapter) -> Div {
    div()
        .text_size(length(a.scales.typography.ui_lg.size))
        .font_weight(weight(&a.scales.typography.ui_lg))
        .mb(length(a.scales.space.step_3))
        .child(label.to_owned())
}

fn button(primary: bool, focused: bool, disabled: bool, a: &ThemeAdapter) -> Div {
    let c = &a.theme.color;
    let s = &a.scales;
    let fill = if disabled {
        c.fill_active
    } else if primary {
        c.accent_base
    } else {
        c.surface_overlay
    };
    let text = if disabled {
        c.text_disabled
    } else if primary {
        c.text_on_accent
    } else {
        c.text_primary
    };
    let border = if disabled {
        c.border_default
    } else if primary {
        c.accent_pressed
    } else {
        c.border_strong
    };
    let control = div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(length(s.metric.button_min_width))
        .h(length(s.metric.button_height))
        .px(length(s.space.step_3))
        .bg(color(fill))
        .text_color(color(text))
        .border(length(s.border.hairline))
        .border_color(color(border))
        .rounded(length(s.radius.sm))
        .child(if disabled {
            "Disabled"
        } else if focused {
            "Focused"
        } else {
            "Rest"
        });
    // The diagnostic shows the same ring geometry a focused control receives.
    div()
        .border(length(s.border.focus))
        .rounded(length(s.radius.md))
        .border_color(color(if focused {
            c.focus_ring
        } else {
            c.surface_chrome
        }))
        .p(length(s.border.focus_offset))
        .child(control)
}

fn shell(dialog: bool, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    let elevation = if dialog {
        a.theme.shadow.dialog
    } else {
        a.theme.shadow.popover
    };
    div()
        .bg(color(a.theme.color.surface_overlay))
        .rounded(length(if dialog { s.radius.lg } else { s.radius.md }))
        .border(length(elevation.ring.width))
        .border_color(color(elevation.ring.color))
        .shadow(shadow(elevation))
        .p(length(s.space.step_4))
        .child(if dialog {
            "Dialog shell · 1 px ring"
        } else {
            "Popover shell · 1 px ring"
        })
}

pub fn render(a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    let mut swatches = div().flex().flex_col().gap(length(s.space.step_1));
    let colors = a
        .theme
        .color
        .entries()
        .into_iter()
        .chain(a.theme.syntax.entries())
        .collect::<Vec<_>>();
    for pair in colors.chunks(2) {
        let mut row = div().flex().gap(length(s.space.step_3));
        for (name, value) in pair {
            row = row.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .w(length(s.space.step_5))
                            .h(length(s.typography.ui_xs.line))
                            .bg(color(*value))
                            .border(length(s.border.hairline))
                            .border_color(color(a.theme.color.border_strong)),
                    )
                    .child((*name).to_owned()),
            );
        }
        swatches = swatches.child(row);
    }
    let left = div()
        .flex_1()
        .min_w(length(s.space.step_0))
        .child(heading("Colour tokens · 43 + 27 syntax", a))
        .child(swatches);

    let mut typography = div().flex().flex_col().gap(length(s.space.step_1));
    let types = [
        ("ui.xs", &s.typography.ui_xs),
        ("ui.xs.strong", &s.typography.ui_xs_strong),
        ("ui.sm", &s.typography.ui_sm),
        ("ui.sm.strong", &s.typography.ui_sm_strong),
        ("ui.md", &s.typography.ui_md),
        ("ui.md.strong", &s.typography.ui_md_strong),
        ("ui.lg", &s.typography.ui_lg),
        ("code.md", &s.typography.code_md),
        ("code.sm", &s.typography.code_sm),
    ];
    for (label, style) in types {
        typography = typography.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(length(style.size))
                .line_height(length(style.line))
                .font_weight(weight(style))
                .child(format!("{label} · System UI"))
                .child(div().font_family(a.code_family()).child("Plex Mono")),
        );
    }
    typography = typography.child(
        div()
            .mt(length(s.space.step_4))
            .text_size(length(s.typography.ui_md.size))
            .line_height(length(s.typography.ui_md.line))
            .child(VIETNAMESE_SAMPLE),
    );
    typography = typography.child(
        div()
            .mt(length(s.space.step_4))
            .child("Plex Mono · Regular / Italic / 600"),
    );
    for (italic, strong) in [(false, false), (true, false), (false, true)] {
        let style = if strong {
            &s.typography.ui_md_strong
        } else {
            &s.typography.code_md
        };
        typography = typography.child(
            div()
                .font_family(a.code_family())
                .text_size(length(s.typography.code_md.size))
                .line_height(length(s.typography.code_md.line))
                .font_weight(weight(style))
                .map(|el| if italic { el.italic() } else { el })
                .child(VIETNAMESE_SAMPLE),
        );
    }
    let mut buttons = div()
        .mt(length(s.space.step_6))
        .child(heading("Control states", a));
    for primary in [true, false] {
        buttons = buttons
            .child(div().mt(length(s.space.step_2)).child(if primary {
                "Primary"
            } else {
                "Secondary"
            }))
            .child(
                div()
                    .flex()
                    .gap(length(s.space.step_2))
                    .child(button(primary, false, false, a))
                    .child(button(primary, true, false, a))
                    .child(button(primary, false, true, a)),
            );
    }
    let middle = div()
        .flex_1()
        .min_w(length(s.space.step_0))
        .child(heading("Typography", a))
        .child(typography)
        .child(buttons);

    let mut icons = div().flex().flex_col().gap(length(s.space.step_1));
    for pair in ICON_NAMES.chunks(2) {
        let mut row = div()
            .flex()
            .gap(length(s.space.step_2))
            .h(length(s.metric.tree_row_height));
        for name in pair {
            row = row.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1_5))
                    .child(
                        svg()
                            .path(format!("icons/{name}.svg"))
                            .size(length(s.metric.icon_sm))
                            .text_color(color(a.theme.color.text_secondary)),
                    )
                    .child(
                        svg()
                            .path(format!("icons/{name}.svg"))
                            .size(length(s.metric.icon_md))
                            .text_color(color(a.theme.color.text_primary)),
                    )
                    .child((*name).to_owned()),
            );
        }
        icons = icons.child(row);
    }
    let underline_color = color(a.theme.color.diag_error);
    let thickness = length(s.metric.squiggle_thickness);
    let line_width = length(s.metric.menu_min_width);
    let pitch = length(s.typography.code_md.line);
    let dot_width = length(s.metric.squiggle_dot);
    let dot_pitch = length(s.metric.squiggle_wavelength);
    let underlines = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (row, wavy) in [(0., true), (1., false)] {
                window.paint_underline(
                    point(bounds.origin.x, bounds.origin.y + pitch * row),
                    line_width,
                    &UnderlineStyle {
                        thickness,
                        color: Some(underline_color),
                        wavy,
                    },
                );
            }
            let mut x = bounds.origin.x;
            while x < bounds.origin.x + line_width {
                window.paint_quad(fill(
                    Bounds::new(
                        point(x, bounds.origin.y + pitch * 2.),
                        size(dot_width, thickness),
                    ),
                    underline_color,
                ));
                x += dot_pitch;
            }
        },
    )
    .w_full()
    .h(length(s.typography.code_md.line * 3.));
    let right = div()
        .flex_1()
        .min_w(length(s.space.step_0))
        .child(heading("Lucide · 35 icons × 14 / 16 px", a))
        .child(icons)
        .child(
            div()
                .mt(length(s.space.step_3))
                .mb(length(s.space.step_2))
                .child("Underlines · wavy / straight / dotted"),
        )
        .child(underlines)
        .child(div().mt(length(s.space.step_3)).child(shell(false, a)))
        .child(div().mt(length(s.space.step_5)).child(shell(true, a)));

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(color(a.theme.color.surface_chrome))
        .text_color(color(a.theme.color.text_primary))
        .font_family(a.ui_family())
        .text_size(length(s.typography.ui_xs.size))
        .line_height(length(s.typography.ui_xs.line))
        .p(length(s.space.step_6))
        .child(
            div()
                .h(length(s.metric.titlebar_height))
                .pl(length(s.space.step_8 * 2.))
                .child(heading(
                    &format!("SQUALL / Tempest · {:?} specimen", a.theme.appearance),
                    a,
                )),
        )
        .child(
            div()
                .flex()
                .gap(length(s.space.step_4))
                .child(left)
                .child(middle)
                .child(right),
        )
}
