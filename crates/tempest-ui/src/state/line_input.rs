//! Text field editing shares the rope, selection commands and composition model.
use super::input::{Composition, InputIdentity};
use std::time::Duration;
use tempest_text::{
    Buffer, EditCommand, EditKind, Movement, SelectionSet, Transaction, UndoHistory,
    edit_transaction, move_selection,
};

pub struct LineInput {
    pub buffer: Buffer,
    pub selections: SelectionSet,
    pub composition: Option<Composition>,
    pub revision: u64,
    pub history: UndoHistory,
    pub multiline: bool,
    pub goal_column: Option<usize>,
}
impl Default for LineInput {
    fn default() -> Self {
        Self {
            buffer: Buffer::new(""),
            selections: SelectionSet::caret(0),
            composition: None,
            revision: 0,
            history: UndoHistory::new(Duration::from_millis(500)),
            multiline: false,
            goal_column: None,
        }
    }
}
impl LineInput {
    pub fn multiline(text: &str) -> Self {
        let buffer = Buffer::new(text);
        Self {
            selections: SelectionSet::caret(buffer.len_bytes()),
            buffer,
            multiline: true,
            ..Self::default()
        }
    }

    pub fn composition(&self) -> Option<&Composition> {
        self.composition
            .as_ref()
            .filter(|c| c.matches(InputIdentity::LineInput, self.revision, &self.selections))
    }
    pub fn visible_snapshot(&self) -> (Buffer, SelectionSet) {
        self.composition()
            .map(|c| c.preview(&self.buffer))
            .unwrap_or_else(|| (self.buffer.snapshot(), self.selections.clone()))
    }
    pub fn text(&self) -> String {
        self.visible_snapshot().0.serialize()
    }
    pub fn apply(&mut self, tx: &Transaction, kind: EditKind, now: Duration) -> bool {
        let changed = !self
            .history
            .apply(tx, &mut self.buffer, &mut self.selections, kind, now)
            .expect("validated line input transaction")
            .edits
            .is_empty();
        self.revision += u64::from(changed);
        if changed {
            self.goal_column = None;
        }
        changed
    }
    pub fn edit(&mut self, command: EditCommand<'_>, kind: EditKind, now: Duration) -> bool {
        if !self.multiline
            && (command == EditCommand::Newline
                || matches!(command, EditCommand::Insert(text) if text.contains(['\r', '\n'])))
        {
            return false;
        }
        if command == EditCommand::Newline
            && let Some(transaction) = self.composition().map(Composition::transaction)
        {
            self.composition = None;
            return self.apply(&transaction, EditKind::Isolated, now);
        }
        let tx = edit_transaction(&self.buffer, self.selections.selections[0], command)
            .expect("valid line input selection");
        self.apply(&tx, kind, now)
    }
    pub fn move_caret(&mut self, movement: Movement, extend: bool) {
        let moved = move_selection(
            &self.buffer,
            self.selections.selections[0],
            movement,
            extend,
            if self.multiline {
                self.goal_column
            } else {
                None
            },
        )
        .expect("valid line input selection");
        self.selections = SelectionSet {
            selections: vec![moved.selection],
        };
        if self.multiline {
            self.goal_column = moved.goal_column;
        }
        self.history.break_group();
    }
    pub fn select_pointer(&mut self, byte: usize, extend: bool, clicks: usize) {
        use unicode_segmentation::UnicodeSegmentation;
        let text = self.buffer.serialize();
        let byte = text
            .grapheme_indices(true)
            .map(|(start, _)| start)
            .chain(std::iter::once(text.len()))
            .take_while(|start| *start <= byte)
            .last()
            .unwrap_or(0);
        let selection = if clicks >= 3 {
            tempest_text::Selection {
                anchor: 0,
                head: text.len(),
            }
        } else if clicks == 2 {
            let range =
                tempest_text::word_range_at_offset(&self.buffer, byte).expect("valid query hit");
            tempest_text::Selection {
                anchor: range.start,
                head: range.end,
            }
        } else {
            tempest_text::Selection {
                anchor: if extend {
                    self.selections.selections[0].anchor
                } else {
                    byte
                },
                head: byte,
            }
        };
        self.selections = SelectionSet {
            selections: vec![selection],
        };
        self.goal_column = None;
        self.history.break_group();
    }
    pub fn replay(&mut self, redo: bool) -> bool {
        let records = if redo {
            self.history.redo(&mut self.buffer, &mut self.selections)
        } else {
            self.history.undo(&mut self.buffer, &mut self.selections)
        }
        .expect("valid line input history");
        let changed = !records.is_empty();
        self.revision += u64::from(changed);
        if changed {
            self.goal_column = None;
        }
        changed
    }
}

pub fn pasted_text(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_input_rejects_newline_and_flattens_pasted_lines() {
        let mut input = LineInput::default();
        for command in [
            EditCommand::Newline,
            EditCommand::Insert("a\nb"),
            EditCommand::Insert("a\rb"),
        ] {
            assert!(!input.edit(command, EditKind::Typing, Duration::ZERO));
        }
        assert_eq!(input.text(), "");
        assert_eq!(input.revision, 0);
        let pasted = pasted_text("one\r\ntwo\nthree\rfour");
        assert!(input.edit(
            EditCommand::Insert(&pasted),
            EditKind::Isolated,
            Duration::ZERO
        ));
        assert_eq!(input.text(), "one two three four");
        assert_eq!(input.revision, 1);
    }

    fn mark(input: &mut LineInput, text: &str) {
        input.composition = Some(Composition::replace(
            &input.buffer,
            &input.selections,
            (InputIdentity::LineInput, input.revision),
            None,
            None,
            text,
            None,
        ));
    }

    #[test]
    fn multiline_enter_inserts_a_newline() {
        let mut input = LineInput::multiline("first");
        assert!(input.edit(EditCommand::Newline, EditKind::Isolated, Duration::ZERO));
        assert_eq!(input.text(), "first\n");
        assert_eq!(input.selections, SelectionSet::caret(6));
    }

    #[test]
    fn single_line_still_rejects_newlines() {
        let mut input = LineInput::default();
        mark(&mut input, "tiếng");
        assert!(!input.edit(EditCommand::Newline, EditKind::Isolated, Duration::ZERO));
        assert_eq!(input.text(), "tiếng");
        assert_eq!(input.buffer.serialize(), "");
        assert!(input.composition().is_some());
    }

    #[test]
    fn multiline_keeps_pasted_newlines() {
        let mut input = LineInput::multiline("");
        assert!(input.edit(
            EditCommand::Insert("one\r\ntwo\nthree"),
            EditKind::Isolated,
            Duration::ZERO,
        ));
        assert_eq!(input.text(), "one\ntwo\nthree");
        assert_eq!(input.buffer.line_count(), 3);
    }

    #[test]
    fn a_mark_on_the_second_line_previews_in_place() {
        let mut input = LineInput::multiline("first\nsecond ");
        mark(&mut input, "tiếng");
        assert_eq!(input.text(), "first\nsecond tiếng");
        assert_eq!(input.buffer.serialize(), "first\nsecond ");
        assert!(input.edit(EditCommand::Newline, EditKind::Isolated, Duration::ZERO));
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "first\nsecond tiếng");
        assert!(input.edit(EditCommand::Newline, EditKind::Isolated, Duration::ZERO));
        assert_eq!(input.text(), "first\nsecond tiếng\n");
    }

    #[test]
    fn undo_crosses_a_newline() {
        let mut input = LineInput::multiline("first");
        assert!(input.edit(EditCommand::Newline, EditKind::Isolated, Duration::ZERO));
        assert!(input.edit(
            EditCommand::Insert("second"),
            EditKind::Typing,
            Duration::ZERO
        ));
        assert!(input.replay(false));
        assert_eq!(input.text(), "first\n");
        assert!(input.replay(false));
        assert_eq!(input.text(), "first");
        assert!(input.replay(true));
        assert!(input.replay(true));
        assert_eq!(input.text(), "first\nsecond");
    }

    #[test]
    fn up_and_down_move_between_lines() {
        let mut input = LineInput::multiline("tiếng\nx\nwords");
        input.selections = SelectionSet::caret("tiế".len());
        input.move_caret(Movement::Down, false);
        assert_eq!(input.selections, SelectionSet::caret("tiếng\nx".len()));
        input.move_caret(Movement::Down, false);
        assert_eq!(input.selections, SelectionSet::caret("tiếng\nx\nwor".len()));
        input.move_caret(Movement::Up, false);
        input.move_caret(Movement::Up, false);
        assert_eq!(input.selections, SelectionSet::caret("tiế".len()));
    }
}
