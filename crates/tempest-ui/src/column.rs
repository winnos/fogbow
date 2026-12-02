//! Column block operations on the active editor view.

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        column::{self, ColumnBlock, Erase},
        documents::{Document, DocumentEdit},
        input::{Composition, InputIdentity},
    },
};
use gpui::{Context, Div, KeyDownEvent, Stateful, Window, div, prelude::*};
use std::{ops::Range, time::Duration};
use tempest_text::{
    AppliedTransaction, Buffer, EditCommand, EditKind, Selection, SelectionSet, Transaction,
};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
        // Native text services get composing keystrokes first. Consume an
        // unhandled Enter or Tab before the editor's literal-input fallback.
        if matches!(event.keystroke.key.as_str(), "enter" | "tab")
            && this.editor_focused()
            && this.column_composing()
        {
            cx.stop_propagation();
        }
    }))
    .when(
        ActionId::ColumnSelectionMode.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ColumnSelectionMode, _, cx| {
                    if let Some(doc) = this
                        .documents
                        .active
                        .and_then(|id| this.documents.get_mut(id))
                    {
                        let mode = &mut doc.views.extras.column.mode;
                        *mode = !*mode;
                        cx.notify();
                    }
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn column_status(&self) -> Option<Div> {
        self.documents.active()?.views.extras.column.mode.then(|| {
            div()
                .debug_selector(|| "status-column".into())
                .flex_shrink_0()
                .child("Column")
        })
    }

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

    pub(crate) fn column_edit(&mut self, command: EditCommand<'_>, cx: &mut Context<Self>) -> bool {
        if self.text_target().is_some() || self.active_refactor_document_busy() {
            return false;
        }
        let Some(erase) = self.documents.active().and_then(|doc| {
            let buffer = doc.buffer.as_ref()?;
            let block = doc.views.extras.column.block_for(&doc.selections)?;
            match command {
                EditCommand::Backspace => Some(column::backspace(buffer, block)),
                EditCommand::Delete => Some(column::delete(buffer, block)),
                _ => None,
            }
        }) else {
            return false;
        };
        match erase {
            Erase::Edit(tx, block) => self.apply_column_command(&tx, block, EditKind::Typing, cx),
            Erase::Moved(block) => self.set_column_block(block, false, cx),
            Erase::Nothing => {
                self.input.goal = None;
                self.reset_caret(cx);
            }
        }
        true
    }

    pub(crate) fn column_paste(
        &mut self,
        text: &str,
        metadata: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_refactor_document_busy() {
            return false;
        }
        let Some((tx, block)) = self.documents.active().and_then(|doc| {
            let buffer = doc.buffer.as_ref()?;
            let block = doc.views.extras.column.block_for(&doc.selections)?;
            Some(column::paste(buffer, block, text, metadata))
        }) else {
            return false;
        };
        self.apply_column_command(&tx, block, EditKind::Isolated, cx);
        true
    }

    fn apply_column_command(
        &mut self,
        tx: &Transaction,
        block: ColumnBlock,
        kind: EditKind,
        cx: &mut Context<Self>,
    ) {
        let start = self.input_started();
        let now = self.input_now();
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && apply_column(doc, tx, block, kind, now)
        {
            self.record_edit(start);
        }
        self.input.goal = None;
        self.reset_caret(cx);
    }

    pub(crate) fn column_insert(
        &mut self,
        range: Option<Range<usize>>,
        explicit_range: bool,
        text: &str,
        now: Duration,
    ) -> Option<bool> {
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))?;
        let block = doc.views.extras.column.block_for(&doc.selections)?;
        let changed = if let Some(range) = range.filter(|_| explicit_range) {
            replace_padded_range(doc, block.clone(), range, text, now)
        } else if block.has_virtual_carets() {
            let (tx, after) = column::insert(doc.buffer.as_ref()?, block, text);
            apply_column(doc, &tx, after, EditKind::Typing, now)
        } else {
            return None;
        };
        if changed {
            self.signature.note(text, doc.selections.selections[0].head);
            doc.completion
                .note(doc.id, &doc.selections, doc.buffer.as_ref());
        }
        Some(changed)
    }

    pub(crate) fn column_begin_composition(
        &mut self,
        range: Option<Range<usize>>,
    ) -> Option<Range<usize>> {
        if self.text_target().is_some() || self.composition().is_some() {
            return range;
        }
        let now = self.input_now();
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return range;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return range;
        };
        let Some(block) = doc.views.extras.column.block_for(&doc.selections) else {
            return range;
        };
        let Some((padding, after)) = column::pad(buffer, block) else {
            return range;
        };
        let original = block.clone();
        let padded_range = range
            .clone()
            .map(|range| range_after_padding(buffer, Some(&padding), range));
        let mut group = None;
        if doc
            .apply(
                DocumentEdit::ColumnPadding(&padding, &mut group),
                EditKind::Isolated,
                now,
            )
            .is_err()
        {
            return range;
        }
        let state = &mut doc.views.extras.column;
        state.block = Some(after);
        state.composition_group = group;
        state.composition_before_padding = Some((doc.version, original));
        padded_range
    }

    fn column_composing(&self) -> bool {
        self.composition().is_some()
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.views.extras.column.block_for(&doc.selections).is_some())
    }

    pub(crate) fn column_cancel_composition(&mut self) -> bool {
        if !self.column_composing() {
            return false;
        }
        self.clear_composition();
        true
    }

    pub(crate) fn column_composition_escape(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if id != ActionId::CollapseSelections || !self.column_cancel_composition() {
            return false;
        }
        self.input.goal = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(crate) fn column_rollback_padding(&mut self) {
        let Some(InputIdentity::Document(id)) = self.input.composition.as_ref().map(|c| c.identity)
        else {
            return;
        };
        let now = self.input_now();
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        let state = &mut doc.views.extras.column;
        let (Some(group), Some((version, original))) = (
            state.composition_group.take(),
            state.composition_before_padding.take(),
        ) else {
            return;
        };
        if doc.version == version
            && doc
                .apply(
                    DocumentEdit::CancelColumnPadding(group),
                    EditKind::Isolated,
                    now,
                )
                .is_ok_and(|records| !records.is_empty())
        {
            doc.views.extras.column.block = Some(original);
            doc.viewport.borrow_mut().reveal_caret = true;
        }
    }
}

impl Document {
    pub(crate) fn apply_composition_commit(
        &mut self,
        transaction: &Transaction,
        kind: EditKind,
        now: Duration,
    ) -> Result<Vec<AppliedTransaction>, String> {
        let state = &mut self.views.extras.column;
        let mut group = state.composition_group.take();
        let padding = state.composition_before_padding.take();
        let block = state.block_for(&transaction.selections_before).is_some();
        let edit = if group.is_some() && padding.is_some_and(|(version, _)| version == self.version)
        {
            DocumentEdit::ColumnJoined(transaction, &mut group)
        } else if block {
            DocumentEdit::Column(transaction)
        } else {
            DocumentEdit::Transaction(transaction)
        };
        let records = match edit {
            DocumentEdit::Transaction(tx) => self.apply_tag_edit(tx, kind, now)?,
            _ => self.apply(edit, kind, now)?,
        };
        self.rewrap_column(&transaction.selections_before);
        Ok(records)
    }

    pub(crate) fn rewrap_column(&mut self, before: &SelectionSet) {
        if let Some(block) = self.views.extras.column.block.as_mut()
            && block.set == *before
            && !block.has_virtual_carets()
        {
            block.set = self.selections.clone();
            block.remeasure_corners = true;
            block
                .virtual_cells
                .resize(self.selections.selections.len(), 0);
        }
    }
}

fn apply_column(
    doc: &mut Document,
    tx: &Transaction,
    mut block: ColumnBlock,
    kind: EditKind,
    now: Duration,
) -> bool {
    let Ok(records) = doc.apply(DocumentEdit::Column(tx), kind, now) else {
        return false;
    };
    let changed = records.iter().any(|record| !record.edits.is_empty());
    block.remeasure_corners |= changed;
    doc.views.extras.column.block = Some(block);
    doc.viewport.borrow_mut().reveal_caret = true;
    changed
}

fn range_after_padding(
    buffer: &Buffer,
    padding: Option<&Transaction>,
    range: Range<usize>,
) -> Range<usize> {
    let shift = |offset: usize| {
        let inserted: usize = padding
            .iter()
            .flat_map(|tx| &tx.changes)
            .take_while(|change| buffer.byte_to_utf16_offset(change.range.start) <= offset)
            .map(|change| change.text().len())
            .sum();
        offset.saturating_add(inserted)
    };
    shift(range.start)..shift(range.end)
}

fn replace_padded_range(
    doc: &mut Document,
    block: ColumnBlock,
    range: Range<usize>,
    text: &str,
    now: Duration,
) -> bool {
    let buffer = doc.buffer.as_ref().expect("column input buffer");
    let identity = (InputIdentity::Document(doc.id), doc.version);
    let stage = |block: &ColumnBlock| {
        let mut padded = buffer.snapshot();
        let mut selections = block.set.clone();
        let padding = column::pad(buffer, block).map(|(tx, _)| {
            tx.apply(&mut padded, &mut selections)
                .expect("valid column padding");
            tx
        });
        let replacement = Composition::replace(
            &padded,
            &selections,
            identity,
            None,
            Some(range_after_padding(buffer, padding.as_ref(), range.clone())),
            text,
            None,
        );
        let changes = replacement.committed_transaction(&padded, true);
        (padding, padded, replacement, changes)
    };

    // Check which virtual lines participate before publishing any padding.
    let (mut padding, padded, replacement, mut changes) = stage(&block);
    let at_utf16 = |byte| padded.byte_to_utf16_offset(byte) as i128;
    let primary_head = at_utf16(replacement.before.selections[0].head);
    let start = at_utf16(replacement.range.start) - primary_head;
    let end = at_utf16(replacement.range.end) - primary_head;
    let mut to_pad = block.clone();
    let mut skipped = Vec::new();
    for (i, (selection, &cells)) in replacement
        .before
        .selections
        .iter()
        .zip(&block.virtual_cells)
        .enumerate()
        .skip(1)
    {
        if cells == 0 {
            continue;
        }
        let head = at_utf16(selection.head);
        let present = changes
            .changes
            .binary_search_by_key(&(head + start, head + end), |change| {
                (at_utf16(change.range.start), at_utf16(change.range.end))
            })
            .is_ok();
        if !present {
            to_pad.virtual_cells[i] = 0;
            skipped.push((block.set.selections[i].head, cells));
        }
    }
    if !skipped.is_empty() {
        (padding, _, _, changes) = stage(&to_pad);
    }

    let mut group = None;
    let edit = if let Some(padding) = padding {
        if doc
            .apply(
                DocumentEdit::ColumnJoined(&padding, &mut group),
                EditKind::Typing,
                now,
            )
            .is_err()
        {
            return false;
        }
        DocumentEdit::ColumnJoined(&changes, &mut group)
    } else {
        DocumentEdit::Column(&changes)
    };
    let Ok(records) = doc.apply(edit, EditKind::Typing, now) else {
        return false;
    };
    let mut after = block;
    after.set = doc.selections.clone();
    after.remeasure_corners = true;
    after.virtual_cells = vec![0; after.set.selections.len()];
    for (byte, cells) in skipped {
        if let Some(byte) = doc.completion.log.map_anchor(byte, identity.1)
            && let Some(index) = after
                .set
                .selections
                .iter()
                .position(|s| *s == Selection::caret(byte))
        {
            after.virtual_cells[index] = cells;
        }
    }
    doc.views.extras.column.block = Some(after);
    doc.viewport.borrow_mut().reveal_caret = true;
    group.is_some() || records.iter().any(|record| !record.edits.is_empty())
}
