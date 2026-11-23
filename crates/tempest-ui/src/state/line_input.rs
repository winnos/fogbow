//! Single-line editing shares the rope, selection commands and composition model.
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
}
impl Default for LineInput {
    fn default() -> Self {
        Self {
            buffer: Buffer::new(""),
            selections: SelectionSet::caret(0),
            composition: None,
            revision: 0,
            history: UndoHistory::new(Duration::from_millis(500)),
        }
    }
}
impl LineInput {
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
        changed
    }
    pub fn edit(&mut self, command: EditCommand<'_>, kind: EditKind, now: Duration) -> bool {
        if command == EditCommand::Newline
            || matches!(command, EditCommand::Insert(text) if text.contains(['\r', '\n']))
        {
            return false;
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
            None,
        )
        .expect("valid line input selection");
        self.selections = SelectionSet {
            selections: vec![moved.selection],
        };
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
}
