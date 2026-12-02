//! HTML tag editing participates in native input and the existing Tab chain.
use gpui::{Context, KeyDownEvent, Modifiers, Window};

use crate::{foundation::Foundation, state::actions::ActionId};

impl Foundation {
    pub(crate) fn begin_composing_tag_edit(&mut self, range: &std::ops::Range<usize>) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.begin_tag_edit(range);
        }
    }

    pub(crate) fn end_tag_edit_for_tab(&mut self, id: ActionId, cx: &mut Context<Self>) {
        // End the tag mirror before completion → snippet → Emmet → closer skip → indent.
        if matches!(id, ActionId::Indent | ActionId::Outdent)
            && let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
            && doc.tag_mirror().is_some()
        {
            doc.end_tag_edit();
            cx.notify();
        }
    }

    pub(crate) fn html_tag_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let mut modifiers = key.modifiers;
        let shift = std::mem::take(&mut modifiers.shift);
        if modifiers != Modifiers::default() {
            return false;
        }
        let action = match (key.key.as_str(), shift) {
            ("escape", false) => ActionId::CollapseSelections,
            ("enter", false) => ActionId::InsertNewline,
            ("tab", false) => ActionId::Indent,
            ("tab", true) => ActionId::Outdent,
            _ => return false,
        };
        self.html_tag_input_action(action, window, cx)
    }

    pub(crate) fn html_tag_input_action(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            id,
            ActionId::CollapseSelections
                | ActionId::InsertNewline
                | ActionId::Indent
                | ActionId::Outdent
        ) || !self.editor_focused()
            || self
                .documents
                .active()
                .and_then(|doc| doc.tag_mirror())
                .is_none()
        {
            return false;
        }
        if id == ActionId::CollapseSelections {
            self.clear_composition();
            self.close_completion();
        } else if self.composition().is_some() {
            self.commit_composition();
        } else {
            return false;
        }
        if id != ActionId::InsertNewline
            && let Some(doc) = self
                .documents
                .active
                .and_then(|id| self.documents.get_mut(id))
        {
            doc.end_tag_edit();
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }
}
