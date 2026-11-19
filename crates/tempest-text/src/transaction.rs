use std::{fmt, ops::Range};

use crate::{Buffer, BytePoint, TextError, buffer::normalize_line_endings};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(byte: usize) -> Self {
        Self {
            anchor: byte,
            head: byte,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

/// Byte-indexed selections. The first is primary; the editor currently uses one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionSet {
    pub selections: Vec<Selection>,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::caret(0)
    }
}

impl SelectionSet {
    pub fn caret(byte: usize) -> Self {
        Self {
            selections: vec![Selection::caret(byte)],
        }
    }

    fn validate(&self, buffer: &Buffer) -> Result<(), TransactionError> {
        if self.selections.is_empty() {
            return Err(TransactionError::EmptySelectionSet);
        }
        for selection in &self.selections {
            buffer.validate_range(&selection.range())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub range: Range<usize>,
    text: String,
}

impl Change {
    pub fn new(range: Range<usize>, text: impl AsRef<str>) -> Self {
        Self {
            range,
            text: normalize_line_endings(text.as_ref()).into_owned(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Every document mutation (typing, undo, redo, IME commit, paste and Reload)
/// is a transaction. Changes are ordered, disjoint ranges in the text BEFORE
/// the transaction. Adjacent changes and same-offset insertions are allowed;
/// same-offset insertions take effect in their listed order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Transaction {
    pub changes: Vec<Change>,
    pub selections_before: SelectionSet,
    pub selections_after: SelectionSet,
}

impl Transaction {
    pub fn new(changes: Vec<Change>, before: SelectionSet, after: SelectionSet) -> Self {
        Self {
            changes,
            selections_before: before,
            selections_after: after,
        }
    }

    /// Validate and stage before publishing either text or selections, so a bad
    /// later change or post-selection leaves the entire document untouched.
    pub fn apply(
        &self,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<AppliedTransaction, TransactionError> {
        if *selections != self.selections_before {
            return Err(TransactionError::StaleSelections);
        }
        self.selections_before.validate(buffer)?;
        let mut previous_end = 0;
        for change in &self.changes {
            buffer.validate_range(&change.range)?;
            if change.range.start < previous_end {
                return Err(TransactionError::UnorderedOrOverlappingChanges);
            }
            previous_end = change.range.end;
        }

        let before = buffer.snapshot();
        let mut staged = buffer.snapshot();
        let mut edits = Vec::with_capacity(self.changes.len());
        let (mut old_cursor, mut new_cursor) = (0, 0);
        for change in &self.changes {
            let start = new_cursor + (change.range.start - old_cursor);
            let end = start + change.range.len();
            let deleted_text = staged.slice(start..end)?.to_string();
            let start_position = staged.byte_to_utf8_position(start);
            let old_end_position = staged.byte_to_utf8_position(end);
            staged.delete(start..end)?;
            // Inverse changes carry exact deleted bytes, including a lone CR
            // that an earlier edit may have placed next to an LF.
            staged
                .rope
                .insert(staged.rope.byte_to_char(start), &change.text);
            let new_end = start + change.text.len();
            edits.push(AppliedEdit {
                old_range: start..end,
                new_range: start..new_end,
                start_position,
                old_end_position,
                new_end_position: staged.byte_to_utf8_position(new_end),
                inserted_text: change.text.clone(),
                deleted_text,
            });
            old_cursor = change.range.end;
            new_cursor = new_end;
        }
        self.selections_after.validate(&staged)?;
        *buffer = staged;
        *selections = self.selections_after.clone();
        Ok(AppliedTransaction {
            before,
            edits,
            selections_before: self.selections_before.clone(),
            selections_after: self.selections_after.clone(),
        })
    }
}

/// Ranges and points are valid at the moment this sequential edit applies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedEdit {
    pub old_range: Range<usize>,
    pub new_range: Range<usize>,
    pub start_position: BytePoint,
    pub old_end_position: BytePoint,
    pub new_end_position: BytePoint,
    pub inserted_text: String,
    pub deleted_text: String,
}

impl AppliedEdit {
    /// Replay on the snapshot immediately before this sequential edit.
    /// Already-applied bytes must not undergo newline normalisation again.
    pub fn apply_to(&self, buffer: &mut Buffer) -> Result<(), TextError> {
        buffer.delete(self.old_range.clone())?;
        buffer.rope.insert(
            buffer.rope.byte_to_char(self.old_range.start),
            &self.inserted_text,
        );
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct AppliedTransaction {
    pub before: Buffer,
    pub edits: Vec<AppliedEdit>,
    pub selections_before: SelectionSet,
    pub selections_after: SelectionSet,
}

impl AppliedTransaction {
    /// The inverse's ranges refer to the complete post-transaction text.
    /// Applying it returns another record, consumed by syntax and LSP too.
    pub fn invert(&self) -> Transaction {
        Transaction::new(
            self.edits
                .iter()
                .map(|edit| Change {
                    range: edit.new_range.clone(),
                    text: edit.deleted_text.clone(),
                })
                .collect(),
            self.selections_after.clone(),
            self.selections_before.clone(),
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransactionError {
    Text(TextError),
    EmptySelectionSet,
    StaleSelections,
    UnorderedOrOverlappingChanges,
}

impl From<TextError> for TransactionError {
    fn from(error: TextError) -> Self {
        Self::Text(error)
    }
}

impl fmt::Display for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(error) => error.fmt(f),
            Self::EmptySelectionSet => f.write_str("a selection set needs a primary selection"),
            Self::StaleSelections => {
                f.write_str("transaction selections do not match the document")
            }
            Self::UnorderedOrOverlappingChanges => {
                f.write_str("changes must be ordered and disjoint")
            }
        }
    }
}

impl std::error::Error for TransactionError {}
