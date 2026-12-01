//! Verbatim paste through the shared clipboard transaction path.
use crate::{
    actions,
    foundation::Foundation,
    state::actions::{ActionContext, ActionId},
};
use gpui::{prelude::*, *};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::PasteSimple.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::PasteSimple, window, cx| {
            this.paste_simple(window, cx);
        }))
    })
}

impl Foundation {
    pub(crate) fn paste_simple(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        if self.dialog.is_some()
            || self.menu.is_some()
            || !ActionId::PasteSimple
                .spec()
                .enabled(&self.action_context(), true)
        {
            return;
        }
        self.tooltips.hide_on_input();
        if self.input_composition().is_some() {
            self.commit_composition();
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste_item_with(item, false, cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }
}
