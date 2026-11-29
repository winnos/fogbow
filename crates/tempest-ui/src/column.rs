//! Column block operations on the active editor view.

use crate::{foundation::Foundation, state::column::ColumnBlock};
use gpui::Context;

impl Foundation {
    pub(crate) fn set_column_block(
        &mut self,
        block: ColumnBlock,
        capped: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        {
            doc.selections = block.set.clone();
            doc.views.extras.column.block = Some(block);
            doc.history.break_group();
            doc.viewport.borrow_mut().reveal_caret = true;
        }
        if capped {
            self.note_selection_cap();
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }
}
