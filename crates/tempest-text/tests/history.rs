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

mod joined {
    use super::*;
    use tempest_text::UndoGroupToken;

    fn apply(
        editor: &mut Editor,
        token: Option<UndoGroupToken>,
        changes: Vec<Change>,
        caret: usize,
    ) -> Option<UndoGroupToken> {
        let transaction = Transaction::new(
            changes,
            editor.selections.clone(),
            SelectionSet::caret(caret),
        );
        editor
            .history
            .apply_joined(
                token,
                &transaction,
                &mut editor.buffer,
                &mut editor.selections,
            )
            .unwrap()
            .1
    }

    fn replace(
        editor: &mut Editor,
        token: Option<UndoGroupToken>,
        range: Range<usize>,
        text: &str,
    ) -> Option<UndoGroupToken> {
        let caret = range.start + text.len();
        apply(editor, token, vec![Change::new(range, text)], caret)
    }

    #[test]
    fn a_joined_apply_extends_the_open_group() {
        let mut editor = Editor::new("a");
        let first = replace(&mut editor, None, 0..1, "bb").unwrap();
        let second = replace(&mut editor, Some(first), 1..2, "c").unwrap();
        assert_ne!(first, second);
        assert_eq!(editor.buffer.to_string(), "bc");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
        assert!(!editor.history.can_undo());
    }

    #[test]
    fn a_joined_apply_after_another_edit_opens_a_new_group() {
        let mut editor = Editor::new("a");
        let first = replace(&mut editor, None, 0..1, "b");
        editor.type_text("c");
        let next = replace(&mut editor, first, 0..1, "d");
        replace(&mut editor, next, 1..2, "e");
        for expected in ["bc", "b", "a"] {
            editor.undo();
            assert_eq!(editor.buffer.to_string(), expected);
        }
    }

    #[test]
    fn undo_of_a_joined_group_restores_the_first_before_version() {
        let mut editor = Editor::new("");
        editor.type_text("abc");
        let before = editor.history.version();
        let before_selection = editor.selections.clone();
        let first = replace(&mut editor, None, 0..1, "dd");
        replace(&mut editor, first, 2..3, "e");
        editor.undo();
        assert_eq!(editor.history.version(), before);
        assert_eq!(editor.selections, before_selection);
    }

    #[test]
    fn redo_replays_every_joined_transaction_in_order() {
        let mut editor = Editor::new("a");
        let first = replace(&mut editor, None, 0..1, "xyz");
        replace(&mut editor, first, 2..3, "!");
        let after = editor.history.version();
        editor.undo();
        let records = editor
            .history
            .redo(&mut editor.buffer, &mut editor.selections)
            .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].edits[0].inserted_text, "xyz");
        assert_eq!(records[1].edits[0].inserted_text, "!");
        assert_eq!(editor.buffer.to_string(), "xy!");
        assert_eq!(editor.history.version(), after);
    }

    #[test]
    fn typing_never_coalesces_into_a_joined_group() {
        let mut editor = Editor::new("a");
        let first = replace(&mut editor, None, 0..1, "b");
        replace(&mut editor, first, 0..1, "c");
        editor.type_text("de");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "c");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
    }

    #[test]
    fn the_first_step_never_joins_the_typing_group_before_cmd_s() {
        let mut editor = Editor::new("");
        editor.type_text("foo");
        editor.history.break_group();
        let first = replace(&mut editor, None, 0..3, "FOO");
        replace(&mut editor, first, 3..3, ";");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "foo");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "");
    }

    #[test]
    fn a_noop_preserves_the_token_and_does_not_claim_a_typing_group() {
        let mut editor = Editor::new("");
        editor.type_text("a");
        assert_eq!(apply(&mut editor, None, Vec::new(), 1), None);
        let first = replace(&mut editor, None, 0..1, "bb");
        assert_eq!(apply(&mut editor, first, Vec::new(), 2), first);
        replace(&mut editor, first, 1..2, "c");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
    }
}

mod joined_after_undo {
    use super::*;
    use tempest_text::UndoGroupToken;

    fn replace(
        editor: &mut Editor,
        token: Option<UndoGroupToken>,
        range: Range<usize>,
        text: &str,
    ) -> Option<UndoGroupToken> {
        let caret = range.start + text.len();
        let transaction = Transaction::new(
            vec![Change::new(range, text)],
            editor.selections.clone(),
            SelectionSet::caret(caret),
        );
        editor
            .history
            .apply_joined(
                token,
                &transaction,
                &mut editor.buffer,
                &mut editor.selections,
            )
            .unwrap()
            .1
    }

    #[test]
    fn a_token_whose_step_was_undone_opens_a_fresh_group() {
        let mut editor = Editor::new("a");
        let first = replace(&mut editor, None, 0..1, "b");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
        replace(&mut editor, first, 0..1, "c");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a");
        assert!(!editor.history.can_undo());
    }

    #[test]
    fn a_token_never_joins_an_earlier_typing_group_left_after_undo() {
        let mut editor = Editor::new("");
        editor.type_text("ab");
        editor.history.break_group();
        let first = replace(&mut editor, None, 0..2, "AB");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "ab");
        replace(&mut editor, first, 2..2, ";");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "ab");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "");
    }
}
