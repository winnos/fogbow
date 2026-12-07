//! Placeholder navigation and local selection validation.
use crate::foundation::Foundation;
use gpui::Context;

impl Foundation {
    pub fn arrange_snippet_scene_ready(&self) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.snippet.as_ref().is_some_and(|session| {
                session.current == 0
                    && session.stops.len() == 3
                    && session.stops.iter().all(|ranges| ranges.len() == 2)
                    && session.mirror_complete(&doc.selections)
            }) && doc.buffer.as_ref().is_some_and(|buffer| {
                buffer.to_string().matches("format(value, options)").count() == 2
            })
        }) && self.completion_ui.accepted > 0
    }

    pub(crate) fn sync_snippet(&mut self) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && doc.snippet.as_ref().is_some_and(|session| {
                doc.read_only_reason.is_some()
                    || !doc.mode.language_features_enabled()
                    || !session.mirror_complete(&doc.selections)
            })
        {
            doc.snippet = None;
        }
    }

    pub(crate) fn end_snippet(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .documents
            .active()
            .is_none_or(|doc| doc.snippet.is_none())
        {
            return false;
        }
        self.flush_pending_command(cx);
        let ended = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .and_then(|doc| doc.snippet.take())
            .is_some();
        if ended {
            self.break_edit_run();
            cx.notify();
        }
        ended
    }

    pub(crate) fn step_snippet(&mut self, backwards: bool, cx: &mut Context<Self>) -> bool {
        self.flush_pending_command(cx);
        self.sync_snippet();
        if self
            .documents
            .active()
            .is_none_or(|doc| doc.snippet.is_none())
        {
            return false;
        }
        self.break_edit_run();
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        let session = doc.snippet.as_mut().unwrap();
        doc.selections = session.step(backwards);
        if session.finished() {
            doc.snippet = None;
        }
        doc.viewport.borrow_mut().reveal_caret = true;
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.reset_caret(cx);
        self.notify_selection_changed(cx);
        cx.notify();
        true
    }
}
