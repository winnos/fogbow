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
use gpui::{Context, Div, Stateful, div, prelude::*};
use std::{ops::Range, time::Duration};
use tempest_text::{EditCommand, EditKind, Selection, SelectionSet, Transaction};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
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
        if !block.has_virtual_carets() {
            return None;
        }
        let changed = if let Some(range) = range.filter(|_| explicit_range) {
            replace_padded_range(doc, block.clone(), range, text, now)
        } else {
            let (tx, after) = column::insert(doc.buffer.as_ref()?, block, text);
            apply_column(doc, &tx, after, EditKind::Typing, now)
        };
        if changed {
            self.signature.note(text, doc.selections.selections[0].head);
            doc.completion
                .note(doc.id, &doc.selections, doc.buffer.as_ref());
        }
        Some(changed)
    }
}

impl Document {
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
        let after_padding = |offset: usize| {
            let shift: usize = padding
                .iter()
                .flat_map(|tx| &tx.changes)
                .take_while(|change| buffer.byte_to_utf16_offset(change.range.start) <= offset)
                .map(|change| change.text().len())
                .sum();
            offset.saturating_add(shift)
        };
        let replacement = Composition::replace(
            &padded,
            &selections,
            identity,
            None,
            Some(after_padding(range.start)..after_padding(range.end)),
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
        let Ok(token) = doc.apply_joined(&padding, None, None) else {
            return false;
        };
        group = token;
        DocumentEdit::Joined(&changes, &mut group, None)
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
