use crate::{
    dock_panels::empty_panel,
    state::dock::ToolWindowId,
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

pub(crate) struct Panel;

impl Panel {
    pub(crate) fn render(&self, trust: Option<bool>, a: &ThemeAdapter) -> AnyElement {
        if trust == Some(true) {
            return div()
                .debug_selector(|| "agent-chat-empty".into())
                .flex()
                .flex_1()
                .child(empty_panel(ToolWindowId::AgentChat, a))
                .into_any_element();
        }
        div()
            .debug_selector(|| "agent-chat-untrusted".into())
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(length(a.scales.space.step_3))
            .text_color(color(a.theme.color.text_muted))
            .child("Agent Chat is disabled in untrusted folders.")
            .into_any_element()
    }
}
