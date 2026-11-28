use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{prelude::*, *};

const WINDOW: ToolWindowId = ToolWindowId::CallHierarchy;

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::CallHierarchyWindow.spec().enabled(context, true),
        |element| {
            element.on_action(
                cx.listener(|this, _: &actions::CallHierarchyWindow, window, cx| {
                    this.toggle_tool_window(WINDOW, window, cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn call_hierarchy_view(&self, a: &ThemeAdapter) -> AnyElement {
        crate::dock_panels::empty_panel(WINDOW, a)
    }
}
