use crate::{
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    framework_lsp::{KINDS, setting, setting_key},
    settings_dialog::page_heading,
    state::{dialog::Dialog, settings_write::edit_framework_server},
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
    web_status::server_name,
};
use gpui::{AnyElement, Context, div, prelude::*};

impl Foundation {
    pub(crate) fn frameworks_settings_page(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let sections: Vec<_> = [
            self.framework_servers_section(a, cx),
            self.alias_settings_section(a, cx),
            self.npm_settings_section(a, cx),
        ]
        .into_iter()
        .flatten()
        .collect();
        div()
            .id("settings-frameworks-page")
            .debug_selector(|| "settings-frameworks-page".into())
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_2))
            .child(page_heading("Frameworks", a))
            .when(sections.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(color(a.theme.color.text_muted))
                        .child("No framework settings available"),
                )
            })
            .children(sections)
            .into_any_element()
    }

    fn framework_servers_section(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        Some(
            div()
                .flex()
                .flex_col()
                .gap(length(a.scales.space.step_2))
                .child(page_heading("Language servers", a))
                .children(KINDS.map(|kind| {
                    let key = setting_key(kind);
                    let enabled = setting(&self.settings, kind);
                    div()
                        .id(key)
                        .debug_selector(move || key.into())
                        .flex()
                        .flex_col()
                        .gap(length(a.scales.space.step_1))
                        .child(
                            div()
                                .id("framework-server-toggle")
                                .flex()
                                .items_center()
                                .gap(length(a.scales.space.step_1))
                                .cursor_pointer()
                                .child(checkbox(
                                    key,
                                    if enabled { Check::On } else { Check::Off },
                                    true,
                                    a,
                                ))
                                .child(format!(
                                    "{} · {}",
                                    server_name(kind),
                                    if enabled { "Auto" } else { "Disabled" }
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let enabled = !setting(&this.settings, kind);
                                    if let Err((title, detail)) = this.write_setting(
                                        |source| edit_framework_server(source, key, enabled),
                                        SettingWrite::FrameworkLanguageServer,
                                        cx,
                                    ) {
                                        this.replace_dialog(Some(Dialog::notice(
                                            title.into(),
                                            detail,
                                        )));
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            div()
                                .text_color(color(a.theme.color.text_muted))
                                .child(self.framework_server_detail(kind)),
                        )
                }))
                .into_any_element(),
        )
    }

    fn alias_settings_section(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        Some(self.import_alias_settings(a, cx))
    }

    fn npm_settings_section(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        let check = if self.settings.npm_check_registry {
            Check::On
        } else {
            Check::Off
        };
        Some(div().flex().flex_col().gap(length(a.scales.space.step_1))
            .child(page_heading("npm", a))
            .child(div().id("npm-check-registry").debug_selector(|| "npm-check-registry".into())
                .flex().items_center().gap(length(a.scales.space.step_1)).cursor_pointer()
                .child(checkbox("npm.checkRegistry", check, true, a))
                .child("Check the npm registry for newer versions")
                .on_click(cx.listener(|this, _, _, cx| {
                    let enabled = !this.settings.npm_check_registry;
                    if let Err((title, detail)) = this.write_setting(
                        |source| crate::state::settings_write::edit_npm_registry(source, enabled),
                        SettingWrite::NpmRegistry,
                        cx,
                    ) {
                        this.replace_dialog(Some(Dialog::notice(title.into(), detail)));
                        cx.notify();
                    }
                })))
            .child(div().text_color(color(a.theme.color.text_muted))
                .child("Contacts the configured npm registry with dependency names. Paused in Power Save Mode."))
            .into_any_element())
    }
}
