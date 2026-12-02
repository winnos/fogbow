use crate::{
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    settings_dialog::{page_heading, settings_button},
    state::{
        dialog::Dialog,
        settings_write::{edit_emmet, edit_stylelint_enabled, edit_tailwind_unknown_class},
        tailwind_unknown::Lint,
    },
    theme_adapter::{ThemeAdapter, color, length, weight},
    typescript::SettingWrite,
    web_status::{server_detail, server_name},
};
use gpui::{prelude::*, *};
use tempest_lsp::web::ServerKind;

impl Foundation {
    pub(crate) fn web_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        div()
            .debug_selector(|| "settings-web-languages-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Web Languages", a))
            .children(
                [ServerKind::Css, ServerKind::Html, ServerKind::Tailwind]
                    .into_iter()
                    .filter_map(|kind| {
                        let state = self.web_server_state(kind);
                        if kind == ServerKind::Tailwind
                            && state.is_none()
                            && !self.web_lsp.seeded_features
                        {
                            return None;
                        }
                        let detail = if state.is_none()
                            && kind != ServerKind::Tailwind
                            && self.project_root.is_some()
                            && self.server_trust().is_none()
                            && !self.lsp_shutdown_started
                        {
                            "Waiting for folder trust"
                        } else {
                            server_detail(state)
                        };
                        Some(server_row(server_name(kind), detail, a))
                    }),
            )
            .child(server_row(
                "Stylelint",
                if self.stylelint_worker_pid().is_some() {
                    "Running"
                } else {
                    "Not started"
                },
                a,
            ))
            .child(div().flex().child(settings_button(
                "settings-web-restart",
                "Restart Web Language Servers",
                self.web_servers_restartable(),
                a,
                cx,
                |this, _, cx| this.restart_web_language_servers(cx),
            )))
            .child(
                div()
                    .id("settings-tailwind-unknown-class")
                    .debug_selector(|| "settings-tailwind-unknown-class".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .cursor_pointer()
                    .child(checkbox(
                        "settings-tailwind-unknown-class-checkbox",
                        if self.settings.tailwind_unknown_class == Lint::Hint {
                            Check::On
                        } else {
                            Check::Off
                        },
                        true,
                        a,
                    ))
                    .child("Show hints for unknown Tailwind classes")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let value = if this.settings.tailwind_unknown_class == Lint::Hint {
                            Lint::Off
                        } else {
                            Lint::Hint
                        };
                        let result = this.write_setting(
                            |source| edit_tailwind_unknown_class(source, value),
                            SettingWrite::TailwindUnknownClass,
                            cx,
                        );
                        if let Some(dialog) = this.settings_dialog.as_mut() {
                            dialog.tailwind_error = result
                                .err()
                                .map(|(summary, detail)| format!("{summary}. {detail}"));
                        }
                        cx.notify();
                    })),
            )
            .when_some(
                self.settings_dialog
                    .as_ref()
                    .and_then(|dialog| dialog.tailwind_error.clone()),
                |el, message| {
                    el.child(
                        div()
                            .text_color(color(a.theme.color.diag_error))
                            .child(message),
                    )
                },
            )
            .child(
                div()
                    .id("settings-stylelint-enabled")
                    .debug_selector(|| "settings-stylelint-enabled".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .cursor_pointer()
                    .child(checkbox(
                        "settings-stylelint-enabled-checkbox",
                        if self.settings.stylelint_enabled {
                            Check::On
                        } else {
                            Check::Off
                        },
                        true,
                        a,
                    ))
                    .child("Enable Stylelint")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let enabled = !this.settings.stylelint_enabled;
                        if let Err((title, detail)) = this.write_setting(
                            |source| edit_stylelint_enabled(source, enabled),
                            SettingWrite::StylelintEnabled,
                            cx,
                        ) {
                            this.replace_dialog(Some(Dialog::notice(title.into(), detail)));
                        }
                        cx.notify();
                    })),
            )
            .child(self.emmet_checkbox(false, a, cx))
            .child(self.emmet_checkbox(true, a, cx))
            .into_any_element()
    }

    fn emmet_checkbox(&self, jsx: bool, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let (id, checkbox_id, label, enabled) = if jsx {
            (
                "settings-emmet-jsx",
                "settings-emmet-jsx-checkbox",
                "Expand Emmet with Tab in JSX and TSX",
                self.settings.emmet_jsx,
            )
        } else {
            (
                "settings-emmet-enabled",
                "settings-emmet-enabled-checkbox",
                "Enable Emmet",
                self.settings.emmet_enabled,
            )
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_1))
            .cursor_pointer()
            .child(checkbox(
                checkbox_id,
                if enabled { Check::On } else { Check::Off },
                true,
                a,
            ))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                let enabled = if jsx {
                    this.settings.emmet_jsx
                } else {
                    this.settings.emmet_enabled
                };
                if let Err((title, detail)) = this.write_setting(
                    |source| edit_emmet(source, jsx, !enabled),
                    SettingWrite::Emmet,
                    cx,
                ) {
                    this.replace_dialog(Some(Dialog::notice(title.into(), detail)));
                }
                cx.notify();
            }))
    }
}

fn server_row(name: &'static str, detail: &str, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    div()
        .debug_selector(move || format!("settings-web-server-{name}"))
        .flex()
        .flex_col()
        .gap(length(s.space.step_0_5))
        .pb(length(s.space.step_2))
        .border_b(length(s.border.hairline))
        .border_color(color(a.theme.color.border_subtle))
        .child(
            div()
                .font_weight(weight(&s.typography.ui_md_strong))
                .child(name),
        )
        .child(
            div()
                .text_color(color(a.theme.color.text_secondary))
                .child(detail.to_owned()),
        )
}
