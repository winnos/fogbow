use crate::{
    state::dock::{TOOL_WINDOWS, ToolWindowId},
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{prelude::*, *};

pub(crate) fn panel(id: ToolWindowId, a: &ThemeAdapter) -> AnyElement {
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
