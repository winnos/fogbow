use std::time::Duration;

use unicode_segmentation::UnicodeSegmentation;

use crate::{AppliedTransaction, Buffer, SelectionSet, Transaction, TransactionError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditKind {
    /// Ordinary character insertion or grapheme deletion, including synthetic input.
    Typing,
    /// Paste, composition commit, reload and other explicitly bounded edits.
    Isolated,
}

/// The end version of a group of isolated edits in one history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UndoGroupToken(u64);

#[derive(Debug)]
struct Group {
    before: u64,
    after: u64,
    inverse: Vec<Transaction>,
}

#[derive(Debug)]
struct Run {
    selections: SelectionSet,
    last_edit: Duration,
}

/// Linear, word-sized undo groups. The caller injects a monotonic timestamp for
/// each edit and calls `break_group` for every cursor command (even away/back).
/// Undo and redo return every applied record, in order, for syntax and LSP.
#[derive(Debug)]
pub struct UndoHistory {
    undo: Vec<Group>,
    redo: Vec<Group>,
    run: Option<Run>,
    pause: Duration,
    version: u64,
    next_version: u64,
}

impl UndoHistory {
    pub fn new(pause: Duration) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
            pause,
            version: 0,
            next_version: 0,
        }
    }

    /// Identity of the current history state; undo restores the previous identity.
    /// New edits always get a fresh identity, including edits after undo.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn break_group(&mut self) {
        self.run = None;
    }

    pub fn apply(
        &mut self,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
        kind: EditKind,
        now: Duration,
    ) -> Result<AppliedTransaction, TransactionError> {
        self.apply_with_join(transaction, buffer, selections, kind, now, None)
    }

    /// Apply an isolated edit, joining only the last group identified by `token`.
    ///
    /// Start with `None` and pass the returned token to each subsequent step.
    /// A stale token starts a new group. An edit with no changes keeps the input
    /// token. Use each token only with the history that issued it.
    pub fn apply_joined(
        &mut self,
        token: Option<UndoGroupToken>,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<(AppliedTransaction, Option<UndoGroupToken>), TransactionError> {
        let applied = self.apply_with_join(
            transaction,
            buffer,
            selections,
            EditKind::Isolated,
            Duration::ZERO,
            token,
        )?;
        let token = if applied.edits.is_empty() {
            token
        } else {
            Some(UndoGroupToken(self.version))
        };
        Ok((applied, token))
    }

    fn apply_with_join(
        &mut self,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
        kind: EditKind,
        now: Duration,
        token: Option<UndoGroupToken>,
    ) -> Result<AppliedTransaction, TransactionError> {
        let applied = transaction.apply(buffer, selections)?;
        if applied.edits.is_empty() {
            self.break_group();
            return Ok(applied);
        }
        let typing = kind == EditKind::Typing && is_typing_edit(&applied);
        let continues = typing
            && self.run.as_ref().is_some_and(|run| {
                run.selections == applied.selections_before
                    && now
                        .checked_sub(run.last_edit)
                        .is_some_and(|elapsed| elapsed < self.pause)
            });
        let joins = token.is_some_and(|token| self.undo.last().is_some_and(|g| g.after == token.0));
        if !continues && !joins {
            self.undo.push(Group {
                before: self.version,
                after: self.version,
                inverse: Vec::new(),
            });
        }
        self.next_version += 1;
        self.version = self.next_version;
        let group = self.undo.last_mut().unwrap();
        group.after = self.version;
        group.inverse.push(applied.invert());
        self.redo.clear();
        // The whitespace belongs to the preceding word, then closes that run.
        let whitespace = applied.edits.iter().any(|edit| {
            edit.inserted_text
                .chars()
                .chain(edit.deleted_text.chars())
                .any(char::is_whitespace)
        });
        self.run = (typing && !whitespace).then(|| Run {
            selections: selections.clone(),
            last_edit: now,
        });
        Ok(applied)
    }

    pub fn undo(
        &mut self,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<Vec<AppliedTransaction>, TransactionError> {
        let Some(group) = self.undo.last() else {
            return Ok(Vec::new());
        };
        let (opposite, records) = replay(group, buffer, selections)?;
        self.version = group.before;
        self.undo.pop();
        self.redo.push(opposite);
        self.break_group();
        Ok(records)
    }

    pub fn redo(
        &mut self,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<Vec<AppliedTransaction>, TransactionError> {
        let Some(group) = self.redo.last() else {
            return Ok(Vec::new());
        };
        let (opposite, records) = replay(group, buffer, selections)?;
        self.version = group.after;
        self.redo.pop();
        self.undo.push(opposite);
        self.break_group();
        Ok(records)
    }
}

fn is_typing_edit(applied: &AppliedTransaction) -> bool {
    let count = applied.edits.len();
    if count == 0
        || count != applied.selections_before.selections.len()
        || count != applied.selections_after.selections.len()
    {
        return false;
    }
    let mut shape = None;
    let (mut old_cursor, mut new_cursor) = (0, 0);
    for ((index, before), edit) in applied
        .selections_before
        .in_document_order()
        .zip(&applied.edits)
    {
        let after = applied.selections_after.selections[index];
        if !before.is_empty() || !after.is_empty() {
            return false;
        }
        // Applied edits use sequential coordinates; before selections still use
        // the original snapshot. Account for every earlier insertion/deletion.
        let Some(gap) = before.head.checked_sub(old_cursor) else {
            return false;
        };
        let head = new_cursor + gap;
        let current_shape = if edit.deleted_text.is_empty() {
            if edit.inserted_text.is_empty()
                || head != edit.old_range.start
                || after.head != edit.new_range.end
            {
                return false;
            }
            0
        } else {
            if !edit.inserted_text.is_empty()
                || edit.deleted_text.graphemes(true).count() != 1
                || (head != edit.old_range.start && head != edit.old_range.end)
                || after.head != edit.new_range.start
            {
                return false;
            }
            if head == edit.old_range.end { 1 } else { 2 }
        };
        if shape.is_some_and(|shape| shape != current_shape) {
            return false;
        }
        shape = Some(current_shape);
        old_cursor = before.head + (edit.old_range.end - head);
        new_cursor = edit.new_range.end;
    }
    true
}

fn replay(
    group: &Group,
    buffer: &mut Buffer,
    selections: &mut SelectionSet,
) -> Result<(Group, Vec<AppliedTransaction>), TransactionError> {
    // Stage the entire group so even a later invalid edit cannot partly undo it.
    let mut staged = buffer.snapshot();
    let mut staged_selections = selections.clone();
    let mut inverse = Vec::with_capacity(group.inverse.len());
    let mut records = Vec::with_capacity(group.inverse.len());
    for stored in group.inverse.iter().rev() {
        let mut transaction = stored.clone();
        // Cursor movement after an edit must not prevent undo of that edit.
        transaction.selections_before = staged_selections.clone();
        let applied = transaction.apply(&mut staged, &mut staged_selections)?;
        let mut opposite = applied.invert();
        opposite.selections_after = stored.selections_before.clone();
        inverse.push(opposite);
        records.push(applied);
    }
    *buffer = staged;
    *selections = staged_selections;
    Ok((
        Group {
            before: group.before,
            after: group.after,
            inverse,
        },
        records,
    ))
}
