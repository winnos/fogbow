use std::time::Duration;

use unicode_segmentation::UnicodeSegmentation;

use crate::{AppliedTransaction, Buffer, LineEnding, SelectionSet, Transaction, TransactionError};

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
    line_endings: Option<(LineEnding, LineEnding)>,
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
    break_generation: u64,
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
            break_generation: 0,
        }
    }

    /// Identity of the current history state; undo restores the previous identity.
    /// New edits always get a fresh identity, including edits after undo.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Changes when an edit run is interrupted, even if the history state stays put.
    pub fn break_generation(&self) -> u64 {
        self.break_generation
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn break_group(&mut self) {
        self.run = None;
        self.break_generation = self.break_generation.wrapping_add(1);
    }

    pub fn apply(
        &mut self,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
        kind: EditKind,
        now: Duration,
    ) -> Result<AppliedTransaction, TransactionError> {
        self.apply_with_join(transaction, buffer, selections, kind, now, (None, None))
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
        self.apply_joined_with_line_ending(token, transaction, buffer, selections, None)
    }

    /// Apply an isolated text and line-ending edit as one undoable change.
    pub fn apply_joined_with_line_ending(
        &mut self,
        token: Option<UndoGroupToken>,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
        line_ending: Option<LineEnding>,
    ) -> Result<(AppliedTransaction, Option<UndoGroupToken>), TransactionError> {
        let before = self.version;
        let applied = self.apply_with_join(
            transaction,
            buffer,
            selections,
            EditKind::Isolated,
            Duration::ZERO,
            (token, line_ending),
        )?;
        let token = if self.version == before {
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
        (token, line_ending): (Option<UndoGroupToken>, Option<LineEnding>),
    ) -> Result<AppliedTransaction, TransactionError> {
        let applied = transaction.apply(buffer, selections)?;
        let line_ending = line_ending.filter(|ending| *ending != buffer.line_ending());
        if applied.edits.is_empty() && line_ending.is_none() {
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
                line_endings: None,
            });
        }
        self.next_version += 1;
        self.version = self.next_version;
        let group = self.undo.last_mut().unwrap();
        group.after = self.version;
        group.inverse.push(applied.invert());
        if let Some(ending) = line_ending {
            let (_, after) = group
                .line_endings
                .get_or_insert((buffer.line_ending(), ending));
            *after = ending;
            buffer.set_line_ending(ending);
        }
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
        let (opposite, records) = replay(group, buffer, selections, false)?;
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
        let (opposite, records) = replay(group, buffer, selections, true)?;
        self.version = group.after;
        self.redo.pop();
        self.undo.push(opposite);
        self.break_group();
        Ok(records)
    }

    /// Start a cancellable isolated group and retain the prior redo entries.
    pub fn apply_provisional(
        &mut self,
        transaction: &Transaction,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<(AppliedTransaction, Option<UndoGroupToken>), TransactionError> {
        let redo = std::mem::take(&mut self.redo);
        let result = self.apply_joined(None, transaction, buffer, selections);
        self.redo = redo;
        result
    }

    /// Roll back only the current provisional group, without making it redoable.
    pub fn cancel_joined(
        &mut self,
        token: UndoGroupToken,
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
    ) -> Result<Vec<AppliedTransaction>, TransactionError> {
        let Some(group) = self.undo.last().filter(|group| group.after == token.0) else {
            return Ok(Vec::new());
        };
        let (_, records) = replay(group, buffer, selections, false)?;
        self.version = group.before;
        self.undo.pop();
        self.break_group();
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EditCommand, Movement, edit_selections, move_selections};

    #[test]
    fn a_no_op_caret_move_advances_break_generation_without_changing_undo() {
        let mut buffer = Buffer::new("");
        let mut selections = SelectionSet::caret(0);
        let mut history = UndoHistory::new(Duration::from_millis(500));
        let tx = edit_selections(&buffer, &selections, EditCommand::Insert("one")).unwrap();
        history
            .apply(
                &tx,
                &mut buffer,
                &mut selections,
                EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();

        let version = history.version();
        let generation = history.break_generation();
        let (moved, _) =
            move_selections(&buffer, &selections, Movement::Right, false, &[None]).unwrap();
        assert_eq!(moved, selections);
        history.break_group();

        assert_eq!(history.break_generation(), generation + 1);
        assert_eq!(history.version(), version);
        assert!(history.can_undo());
        assert!(!history.can_redo());
        history.undo(&mut buffer, &mut selections).unwrap();
        assert_eq!(buffer.to_string(), "");
        assert_eq!(selections, SelectionSet::caret(0));
        assert!(!history.can_undo());
        assert!(history.can_redo());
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
    redo: bool,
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
    if let Some((before, after)) = group.line_endings {
        staged.set_line_ending(if redo { after } else { before });
    }
    *buffer = staged;
    *selections = staged_selections;
    Ok((
        Group {
            before: group.before,
            after: group.after,
            inverse,
            line_endings: group.line_endings,
        },
        records,
    ))
}
