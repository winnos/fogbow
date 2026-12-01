//! The Completion settings page for built-in postfix templates.
use gpui::{prelude::*, *};

use crate::{
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    settings_dialog::page_heading,
    state::{
        postfix::{TEMPLATES, disabled},
        settings_write::toggle_postfix,
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

impl Foundation {
    pub(crate) fn settings_postfix_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let dialog = self.settings_dialog.as_mut().unwrap();
        let selected = dialog.postfix_selected;
        match key.key.as_str() {
            "up" | "down" => {
                let next = if key.key == "up" {
                    selected.saturating_sub(1)
                } else {
                    (selected + 1).min(TEMPLATES.len())
                };
                dialog.postfix_selected = next;
                self.refactor_gen
                    .postfix_settings_scroll
                    .scroll_to_item(next, ScrollStrategy::Nearest);
                cx.notify();
            }
            "space" => self.toggle_postfix_row(selected, cx),
            _ => return false,
        }
        true
    }

    fn toggle_postfix_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let result = self.write_setting(
            |source| {
                toggle_postfix(
                    source,
                    row.checked_sub(1).and_then(|index| TEMPLATES.get(index)),
                )
            },
            SettingWrite::Postfix,
            cx,
        );
        if let Some(dialog) = &mut self.settings_dialog {
            dialog.postfix_selected = row;
            dialog.postfix_error = result
                .err()
                .map(|(title, detail)| format!("{title}. {detail}"));
        }
        cx.notify();
    }

    pub(crate) fn settings_postfix_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let dialog = self.settings_dialog.as_ref().unwrap();
        div()
            .id("settings-postfix-page")
            .debug_selector(|| "settings-postfix-page".into())
            .size_full()
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Postfix Templates", a))
            .when_some(dialog.postfix_error.clone(), |el, error| {
                el.child(
                    div()
                        .text_color(color(a.theme.color.diag_error))
                        .child(error),
                )
            })
            .child(
                div().flex_1().min_h(length(s.space.step_0)).child(
                    uniform_list(
                        "settings-postfix-list",
                        TEMPLATES.len() + 1,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let disabled = disabled(&this.settings.postfix_disabled);
                            range
                                .map(|row| this.settings_postfix_row(row, &disabled, cx))
                                .collect()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.refactor_gen.postfix_settings_scroll),
                ),
            )
            .into_any_element()
    }

    fn settings_postfix_row(
        &self,
        row: usize,
        disabled: &std::collections::HashSet<&str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let dialog = self.settings_dialog.as_ref().unwrap();
        let template = row.checked_sub(1).and_then(|index| TEMPLATES.get(index));
        let checked = template.map_or(self.settings.postfix_enabled, |template| {
            !disabled.contains(template.key)
        });
        div()
            .id(("settings-postfix-row", row))
            .debug_selector(move || format!("settings-postfix-row-{row}"))
            .w_full()
            .h(length(s.metric.button_height + s.space.step_3))
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .text_size(length(s.typography.ui_sm.size))
            .cursor_pointer()
            .when(dialog.postfix_selected == row, |el| {
                el.bg(color(c.fill_selected))
            })
            .when(dialog.postfix_selected != row, |el| {
                el.hover(|el| el.bg(color(c.fill_hover)))
            })
            .child(checkbox(
                "settings-postfix-check",
                if checked { Check::On } else { Check::Off },
                true,
                a,
            ))
            .when_some(template, |el, template| {
                el.child(
                    div()
                        .w(length(s.metric.settings_postfix_key_width))
                        .flex_shrink_0()
                        .font_family(s.font.code.family.clone())
                        .child(format!(".{}", template.key)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .flex()
                    .flex_col()
                    .child(
                        div().text_ellipsis().child(
                            template.map_or("Enable postfix completion", |template| {
                                template.description
                            }),
                        ),
                    )
                    .when_some(template, |el, template| {
                        el.child(
                            div()
                                .text_ellipsis()
                                .text_color(color(c.text_muted))
                                .child(template.example),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_postfix_row(row, cx)))
    }
}
