//! The linked edit borrows the editor's snippet mirrors and owns temporary history.
use super::{
    documents::{Document, DocumentEdit},
    snippet::SnippetSession,
};
use std::{ops::Range, time::Duration};
use tempest_text::{Buffer, EditKind, Selection, SelectionSet, UndoHistory};

pub(crate) struct RenameSession {
    base: Buffer,
    history: UndoHistory,
    selections: SelectionSet,
    dirty: bool,
    pub(crate) original: String,
    pub(crate) dialog_only: bool,
}

impl RenameSession {
    pub(crate) fn start(
        doc: &mut Document,
        primary: Range<usize>,
        mut occurrences: Vec<Range<usize>>,
    ) -> Option<Self> {
        let base = doc.buffer.as_ref()?.snapshot();
        let original = base.slice(primary.clone()).ok()?.to_string();
        if original.is_empty() || original.contains(['\r', '\n']) {
            return None;
        }
        occurrences.sort_unstable_by_key(|range| (range.start, range.end));
        occurrences.dedup();
        // Highlights can be broader than renameable names, for example a quoted
        // property. Mirror only disjoint ranges containing the original text.
        occurrences.retain(|range| {
            (range.end <= primary.start || range.start >= primary.end)
                && base
                    .slice(range.clone())
                    .is_ok_and(|text| text.chunks().flat_map(str::bytes).eq(original.bytes()))
        });
        let mut ranges = vec![primary.clone()];
        for range in occurrences {
            if ranges.len() == 1 || ranges.last()?.end <= range.start {
                ranges.push(range);
            }
        }
        let dialog_only = ranges.len() > SelectionSet::MAX;
        if dialog_only {
            ranges.truncate(1);
        }
        let mut selections = SelectionSet {
            selections: ranges
                .iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        selections.normalize();
        let final_stop = primary.end..primary.end;
        let snippet = SnippetSession::start(vec![ranges, vec![final_stop]], &selections)?;
        doc.history.break_group();
        let history = std::mem::replace(
            &mut doc.history,
            UndoHistory::new(Duration::from_millis(500)),
        );
        let selections = std::mem::replace(&mut doc.selections, selections);
        doc.snippet = Some(snippet);
        doc.pairs.clear();
        Some(Self {
            base,
            history,
            selections,
            dirty: doc.dirty,
            original,
            dialog_only,
        })
    }

    pub(crate) fn name(doc: &Document) -> Option<String> {
        let range = doc.snippet.as_ref()?.stops.first()?.first()?.clone();
        Some(doc.buffer.as_ref()?.slice(range).ok()?.to_string())
    }

    /// Revert through the normal document edit path so syntax, folds and
    /// diagnostics see the inverse edits. The private history is discarded.
    pub(crate) fn restore(self, doc: &mut Document) -> bool {
        doc.snippet = None;
        let reason = doc.read_only_reason.take();
        while doc.history.can_undo() {
            if doc
                .apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
                .is_err()
            {
                break;
            }
        }
        doc.read_only_reason = reason;
        if doc.buffer.as_ref().is_none_or(|text| {
            text.line_ending() != self.base.line_ending()
                || text.len_bytes() != self.base.len_bytes()
                || !text
                    .chunks(0..text.len_bytes())
                    .unwrap()
                    .flat_map(str::bytes)
                    .eq(self
                        .base
                        .chunks(0..self.base.len_bytes())
                        .unwrap()
                        .flat_map(str::bytes))
        }) {
            return false;
        }
        doc.history = self.history;
        doc.selections = self.selections;
        doc.dirty = self.dirty;
        if let Some(edits) = &mut doc.lsp_edits {
            edits.clear();
        }
        if let Some(edits) = &mut doc.web_edits {
            edits.clear();
        }
        true
    }
}
