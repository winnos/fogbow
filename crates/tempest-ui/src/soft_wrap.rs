//! Soft wrap preferences and the focused-view action.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::Document,
        editor_groups::GroupId,
        settings::Settings,
        wrap,
    },
};
use gpui::{prelude::*, *};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::ToggleSoftWrap.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::ToggleSoftWrap, _, cx| {
                this.toggle_soft_wrap(cx);
            }))
        },
    )
}

pub(crate) fn can_wrap(doc: &Document) -> bool {
    doc.buffer.is_some()
        && doc.view.is_none()
        && doc.merge().is_none()
        && doc.mode.language_features_enabled()
}

pub(crate) fn enabled(settings: &Settings, doc: &Document, pane: GroupId) -> bool {
    let override_on = doc.view_of(pane).extras.wrap.override_on;
    let eligible = can_wrap(doc);
    let matched = eligible
        && override_on.is_none()
        && !settings.soft_wrap
        && doc
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| wrap::file_matches(&settings.soft_wrap_files, name));
    wrap::enabled(settings.soft_wrap, matched, override_on, !eligible)
}

impl Foundation {
    pub(crate) fn toggle_soft_wrap(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.documents.active else {
            return;
        };
        let Some(doc) = self.documents.get_mut(id).filter(|doc| can_wrap(doc)) else {
            return;
        };
        let on = enabled(&self.settings, doc, doc.views.live);
        doc.views.extras.wrap.override_on = Some(!on);
        let mut viewport = doc.viewport.borrow_mut();
        viewport.restore_top = viewport.restore_top || viewport.top_text.is_some();
        if on {
            viewport.wrap = None;
            viewport.content_width = 0.;
        }
        self.input.wrap_navigation = None;
        cx.notify();
    }
}
