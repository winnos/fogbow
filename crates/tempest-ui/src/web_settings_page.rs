use crate::{
    foundation::Foundation,
    settings_dialog::{page_heading, settings_button},
    theme_adapter::{ThemeAdapter, color, length, weight},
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
            .child(server_row("Stylelint", "Not started", a))
            .child(div().flex().child(settings_button(
                "settings-web-restart",
                "Restart Web Language Servers",
                self.web_servers_restartable(),
                a,
                cx,
                |this, _, cx| this.restart_web_language_servers(cx),
            )))
            .into_any_element()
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
