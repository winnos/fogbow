use std::{ops::Range, time::Duration};

use proptest::prelude::*;
use tempest_text::{Buffer, Change, EditKind, Selection, SelectionSet, Transaction, UndoHistory};

struct Editor {
    buffer: Buffer,
    selections: SelectionSet,
    history: UndoHistory,
    now: Duration,
}

impl Editor {
    fn new(text: &str) -> Self {
        Self {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(0),
            history: UndoHistory::new(Duration::from_millis(500)),
            now: Duration::ZERO,
        }
    }

    fn change(&mut self, range: Range<usize>, text: &str, kind: EditKind) {
        let after = SelectionSet::caret(range.start + text.len());
        self.history
            .apply(
                &Transaction::new(
                    vec![Change::new(range, text)],
                    self.selections.clone(),
                    after,
                ),
                &mut self.buffer,
                &mut self.selections,
                kind,
                self.now,
            )
            .unwrap();
        self.now += Duration::from_millis(10);
    }

    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            let byte = self.selections.selections[0].head;
            self.change(byte..byte, &ch.to_string(), EditKind::Typing);
        }
    }

    fn undo(&mut self) {
        self.history
            .undo(&mut self.buffer, &mut self.selections)
            .unwrap();
    }

    fn redo(&mut self) {
        self.history
            .redo(&mut self.buffer, &mut self.selections)
            .unwrap();
    }
}

#[test]
fn typing_run_undoes_as_one_word_group() {
    let mut editor = Editor::new("");
    editor.type_text("hello");
    let records = editor
        .history
        .undo(&mut editor.buffer, &mut editor.selections)
        .unwrap();
    assert_eq!(records.len(), 5);
    assert_eq!(editor.buffer.to_string(), "");
    assert!(!editor.history.can_undo());
    assert!(editor.history.can_redo());
    // Consumers can replay the returned sequential records without consulting history.
    let mut replayed = String::from("hello");
    for record in records {
        assert_eq!(record.before.to_string(), replayed);
        for edit in record.edits {
            replayed.replace_range(edit.old_range, &edit.inserted_text);
        }
    }
    assert_eq!(replayed, "");
    editor.redo();
    assert_eq!(editor.buffer.to_string(), "hello");
}

#[test]
fn whitespace_after_word_closes_group() {
    let mut editor = Editor::new("");
    editor.type_text("hello world again");
    for expected in ["hello world ", "hello ", ""] {
        editor.undo();
        assert_eq!(editor.buffer.to_string(), expected);
    }
    for expected in ["hello ", "hello world ", "hello world again"] {
        editor.redo();
        assert_eq!(editor.buffer.to_string(), expected);
    }
}

#[test]
fn cursor_jump_closes_group() {
    let mut editor = Editor::new("");
    editor.type_text("one");
    editor.history.break_group();
    editor.selections = SelectionSet::caret(0);
    editor.type_text("two");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "one");
    assert_eq!(editor.selections, SelectionSet::caret(0));
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "");
    // A jump away and back still closes the group.
    editor.type_text("a");
    editor.history.break_group();
    editor.type_text("b");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "a");
}

#[test]
fn pause_closes_group() {
    for gap in [Duration::from_millis(500), Duration::from_secs(1)] {
        let mut editor = Editor::new("");
        editor.type_text("a");
        editor.now = gap;
        editor.type_text("b");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
    }
    let mut editor = Editor::new("");
    editor.type_text("a");
    editor.now = Duration::from_millis(499);
    editor.type_text("b");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "");
}

#[test]
fn new_edit_clears_redo() {
    let mut editor = Editor::new("");
    editor.type_text("old");
    editor.undo();
    editor.type_text("new");
    assert!(!editor.history.can_redo());
    editor.redo();
    assert_eq!(editor.buffer.to_string(), "new");
}

#[test]
fn undo_redo_restores_selection() {
    let mut editor = Editor::new("old text");
    let before = SelectionSet {
        selections: vec![Selection { anchor: 3, head: 0 }],
    };
    editor.selections = before.clone();
    editor.change(0..3, "mới", EditKind::Isolated);
    let after = editor.selections.clone();
    editor.selections = SelectionSet::caret(8);
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "old text");
    assert_eq!(editor.selections, before);
    editor.redo();
    assert_eq!(editor.buffer.to_string(), "mới text");
    assert_eq!(editor.selections, after);
}

#[test]
fn backspace_then_retype_within_word_stays_one_group() {
    let mut editor = Editor::new("");
    editor.type_text("tieng");
    editor.change(4..5, "", EditKind::Typing);
    editor.change(3..4, "", EditKind::Typing);
    editor.type_text("ếng");
    let final_text = editor.buffer.to_string();
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "");
    editor.redo();
    assert_eq!(editor.buffer.to_string(), final_text);
}

#[test]
fn forward_delete_and_combining_grapheme_deletes_coalesce() {
    let mut editor = Editor::new("e\u{301}👩‍💻x");
    editor.change(0..3, "", EditKind::Typing);
    editor.change(0..11, "", EditKind::Typing);
    assert_eq!(editor.buffer.to_string(), "x");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "e\u{301}👩‍💻x");
    editor.redo();
    assert_eq!(editor.buffer.to_string(), "x");
}

#[test]
fn isolated_paste_and_multi_change_are_single_separate_groups() {
    let mut editor = Editor::new("");
    editor.type_text("a");
    editor.change(1..1, "pasted text", EditKind::Isolated);
    editor.type_text("z");
    for expected in ["apasted text", "a", ""] {
        editor.undo();
        assert_eq!(editor.buffer.to_string(), expected);
    }
    let transaction = Transaction::new(
        vec![Change::new(0..0, "a"), Change::new(0..0, "b")],
        editor.selections.clone(),
        SelectionSet::caret(2),
    );
    editor
        .history
        .apply(
            &transaction,
            &mut editor.buffer,
            &mut editor.selections,
            EditKind::Typing,
            editor.now,
        )
        .unwrap();
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "");
    editor.redo();
    assert_eq!(editor.buffer.to_string(), "ab");
}

#[test]
fn failed_apply_and_failed_replay_leave_history_and_document_unchanged() {
    let mut editor = Editor::new("");
    editor.type_text("ab");
    editor.undo();
    let bad = Transaction::new(
        vec![Change::new(99..99, "x")],
        editor.selections.clone(),
        SelectionSet::caret(100),
    );
    assert!(
        editor
            .history
            .apply(
                &bad,
                &mut editor.buffer,
                &mut editor.selections,
                EditKind::Typing,
                editor.now
            )
            .is_err()
    );
    assert!(editor.history.can_redo());
    editor.redo();
    // Simulate an invalidated document to exercise whole-group failure atomicity.
    editor.buffer = Buffer::new("😀");
    let before = editor.buffer.to_string();
    let selection_before = editor.selections.clone();
    assert!(
        editor
            .history
            .undo(&mut editor.buffer, &mut editor.selections)
            .is_err()
    );
    assert_eq!(editor.buffer.to_string(), before);
    assert_eq!(editor.selections, selection_before);
    assert!(editor.history.can_undo());
    assert!(!editor.history.can_redo());
}

proptest! {
    #[test]
    fn grouped_undo_redo_roundtrips_words_and_selections(words in prop::collection::vec("[a-zé]{1,12}", 1..12)) {
        let mut editor = Editor::new("");
        let text = words.join(" ");
        editor.type_text(&text);
        let after = editor.selections.clone();
        while editor.history.can_undo() { editor.undo(); }
        prop_assert_eq!(editor.buffer.to_string(), "");
        prop_assert_eq!(&editor.selections, &SelectionSet::caret(0));
        while editor.history.can_redo() { editor.redo(); }
        prop_assert_eq!(editor.buffer.to_string(), text);
        prop_assert_eq!(editor.selections, after);
    }
}

#[test]
fn deleting_whitespace_after_a_word_closes_group_in_both_directions() {
    for backwards in [true, false] {
        let mut editor = Editor::new("one two");
        editor.selections = SelectionSet::caret(if backwards { 7 } else { 0 });
        for _ in 0..7 {
            let byte = editor.selections.selections[0].head;
            let range = if backwards {
                byte - 1..byte
            } else {
                byte..byte + 1
            };
            editor.change(range, "", EditKind::Typing);
        }
        assert_eq!(editor.buffer.to_string(), "");
        editor.undo();
        assert_eq!(
            editor.buffer.to_string(),
            if backwards { "one" } else { "two" }
        );
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "one two");
        editor.redo();
        editor.redo();
        assert_eq!(editor.buffer.to_string(), "");
    }
}

#[test]
fn word_delete_after_typing_is_its_own_undo_group() {
    // The editor sends Option-Backspace and Cmd-Backspace as Typing edits.
    let mut editor = Editor::new("");
    editor.type_text("tiếng");
    editor.change(0..editor.buffer.len_bytes(), "", EditKind::Typing);
    assert_eq!(editor.buffer.to_string(), "");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "tiếng");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "");
}
