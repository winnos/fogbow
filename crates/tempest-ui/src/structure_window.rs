use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
    },
};
use gpui::{prelude::*, *};

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::Structure.spec().enabled(context, true),
        |element| {
            element.on_action(cx.listener(|this, _: &actions::Structure, window, cx| {
                this.toggle_tool_window(ToolWindowId::Structure, window, cx);
            }))
        },
    )
}
