use crate::{
    foundation::Foundation,
    settings_dialog::page_heading,
    theme_adapter::{ThemeAdapter, color, length},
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
        _a: &ThemeAdapter,
        _cx: &Context<Self>,
    ) -> Option<AnyElement> {
        None
    }

    fn alias_settings_section(&self, _a: &ThemeAdapter, _cx: &Context<Self>) -> Option<AnyElement> {
        None
    }

    fn npm_settings_section(&self, _a: &ThemeAdapter, _cx: &Context<Self>) -> Option<AnyElement> {
        None
    }
}
