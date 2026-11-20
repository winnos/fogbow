use std::time::Duration;

use tempest_text::{
    Buffer, EditCommand, EditKind, Replacement, Selection, SelectionSet, Transaction, UndoHistory,
    edit_selections, replace_each,
};

fn carets(bytes: &[usize]) -> SelectionSet {
    SelectionSet {
        selections: bytes.iter().map(|&byte| Selection::caret(byte)).collect(),
    }
}

fn apply(buffer: &mut Buffer, selections: &mut SelectionSet, transaction: &Transaction) {
    transaction.apply(buffer, selections).unwrap();
}

#[test]
fn insert_at_three_carets_is_one_transaction_with_three_changes() {
    let mut buffer = Buffer::new("a\nb\nc");
    let mut selections = carets(&[0, 2, 4]);
    let transaction = edit_selections(&buffer, &selections, EditCommand::Insert("x")).unwrap();
    assert_eq!(transaction.changes.len(), 3);
    let record = transaction.apply(&mut buffer, &mut selections).unwrap();
    assert_eq!(record.edits.len(), 3);
    assert_eq!(buffer.to_string(), "xa\nxb\nxc");
}

#[test]
fn backspace_at_adjacent_carets_merges_the_deleted_ranges() {
    for (text, positions, expected) in [("abc", vec![2, 3], "a"), ("ae\u{301}b", vec![2, 4], "ab")]
    {
        let mut buffer = Buffer::new(text);
        let mut selections = carets(&positions);
        let transaction = edit_selections(&buffer, &selections, EditCommand::Backspace).unwrap();
        assert_eq!(transaction.changes.len(), 1);
        apply(&mut buffer, &mut selections, &transaction);
        assert_eq!(buffer.to_string(), expected);
        assert_eq!(selections, SelectionSet::caret(1));
    }
}

#[test]
fn typing_replaces_every_selection() {
    let mut buffer = Buffer::new("one two three");
    let mut selections = SelectionSet {
        selections: vec![
            Selection { anchor: 3, head: 0 },
            Selection { anchor: 4, head: 7 },
            Selection {
                anchor: 13,
                head: 8,
            },
        ],
    };
    let transaction = edit_selections(&buffer, &selections, EditCommand::Insert("ế")).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "ế ế ế");
    assert_eq!(selections, carets(&[3, 7, 11]));
}

#[test]
fn selections_after_account_for_earlier_changes() {
    let mut buffer = Buffer::new("a b c");
    let mut selections = carets(&[0, 2, 4]);
    let transaction = edit_selections(&buffer, &selections, EditCommand::Insert("👩‍💻")).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(selections, carets(&[11, 24, 37]));
    assert_eq!(buffer.to_string(), "👩‍💻a 👩‍💻b 👩‍💻c");
    let transaction = edit_selections(&buffer, &selections, EditCommand::Backspace).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "a b c");
    assert_eq!(selections, carets(&[0, 2, 4]));
}

#[test]
fn edit_with_the_primary_last_in_document_order_keeps_it_primary() {
    let mut buffer = Buffer::new("a b c");
    let mut selections = carets(&[4, 0, 2]);
    let transaction = edit_selections(&buffer, &selections, EditCommand::Insert("x")).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "xa xb xc");
    assert_eq!(selections, carets(&[7, 1, 4]));
}

#[test]
fn edit_with_the_primary_in_the_middle_applies_in_document_order() {
    let mut buffer = Buffer::new("a b c");
    let mut selections = carets(&[2, 0, 4]);
    let transaction = edit_selections(&buffer, &selections, EditCommand::Insert("x")).unwrap();
    assert_eq!(
        transaction
            .changes
            .iter()
            .map(|change| change.range.clone())
            .collect::<Vec<_>>(),
        vec![0..0, 2..2, 4..4]
    );
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "xa xb xc");
    assert_eq!(selections, carets(&[4, 1, 7]));
}

#[test]
fn replace_each_leaves_the_requested_selection_inside_each_text() {
    let mut buffer = Buffer::new("a b c");
    let mut selections = carets(&[4, 0, 2]);
    let replacements = vec![
        Replacement {
            range: 4..5,
            text: "(ế)".into(),
            selection_in_text: Selection { anchor: 4, head: 1 },
        },
        Replacement {
            range: 0..1,
            text: "[x]".into(),
            selection_in_text: Selection::caret(1),
        },
        Replacement {
            range: 2..3,
            text: "\r\n!".into(),
            selection_in_text: Selection::caret(1),
        },
    ];
    let transaction = replace_each(&buffer, &selections, &replacements).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "[x] \n! (ế)");
    assert_eq!(
        selections,
        SelectionSet {
            selections: vec![
                Selection {
                    anchor: 11,
                    head: 8
                },
                Selection::caret(1),
                Selection::caret(5)
            ]
        }
    );
    assert!(replace_each(&buffer, &selections, &[]).is_err());
    let invalid = [Replacement {
        range: 0..0,
        text: "ế".into(),
        selection_in_text: Selection::caret(1),
    }];
    assert!(replace_each(&buffer, &SelectionSet::caret(0), &invalid).is_err());
}

struct Editor {
    buffer: Buffer,
    selections: SelectionSet,
    history: UndoHistory,
    now: Duration,
}

impl Editor {
    fn new(text: &str, selections: SelectionSet) -> Self {
        Self {
            buffer: Buffer::new(text),
            selections,
            history: UndoHistory::new(Duration::from_millis(500)),
            now: Duration::ZERO,
        }
    }

    fn apply(&mut self, transaction: Transaction) {
        self.history
            .apply(
                &transaction,
                &mut self.buffer,
                &mut self.selections,
                EditKind::Typing,
                self.now,
            )
            .unwrap();
        self.now += Duration::from_millis(10);
    }

    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            self.apply(
                edit_selections(
                    &self.buffer,
                    &self.selections,
                    EditCommand::Insert(&ch.to_string()),
                )
                .unwrap(),
            );
        }
    }

    fn undo(&mut self) {
        self.history
            .undo(&mut self.buffer, &mut self.selections)
            .unwrap();
    }
}

#[test]
fn typing_a_word_at_three_carets_is_one_undo_step() {
    for positions in [&[4, 0, 2][..], &[2, 0, 4][..]] {
        let mut editor = Editor::new("a b c", carets(positions));
        editor.type_text("tiếng");
        assert_eq!(editor.buffer.to_string(), "tiếnga tiếngb tiếngc");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), "a b c");
        assert_eq!(editor.selections, carets(positions));
        assert!(!editor.history.can_undo());
        editor
            .history
            .redo(&mut editor.buffer, &mut editor.selections)
            .unwrap();
        assert_eq!(editor.buffer.to_string(), "tiếnga tiếngb tiếngc");
    }
}

#[test]
fn whitespace_at_three_carets_closes_the_undo_run() {
    let mut editor = Editor::new("a b c", carets(&[4, 0, 2]));
    editor.type_text("x");
    let replacements = editor
        .selections
        .selections
        .iter()
        .enumerate()
        .map(|(index, selection)| Replacement {
            range: selection.range(),
            text: if index == 2 { " " } else { "y" }.into(),
            selection_in_text: Selection::caret(1),
        })
        .collect::<Vec<_>>();
    editor.apply(replace_each(&editor.buffer, &editor.selections, &replacements).unwrap());
    let before = editor.buffer.to_string();
    editor.type_text("z");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), before);
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "a b c");
}

#[test]
fn undo_restores_all_three_carets() {
    let selections = carets(&[4, 0, 2]);
    let mut editor = Editor::new("a b c", selections.clone());
    editor.type_text("x");
    let after = editor.selections.clone();
    editor.undo();
    assert_eq!(editor.selections, selections);
    editor
        .history
        .redo(&mut editor.buffer, &mut editor.selections)
        .unwrap();
    assert_eq!(editor.selections, after);
}

#[test]
fn multi_caret_deletions_group_and_secondary_whitespace_closes_the_run() {
    for (text, positions, command, expected) in [
        ("ab cd ef", vec![8, 2, 5], EditCommand::Backspace, "a c e"),
        ("ab cd ef", vec![6, 0, 3], EditCommand::Delete, "b d f"),
    ] {
        let mut editor = Editor::new(text, carets(&positions));
        editor.apply(edit_selections(&editor.buffer, &editor.selections, command).unwrap());
        assert_eq!(editor.buffer.to_string(), expected);
        editor.apply(edit_selections(&editor.buffer, &editor.selections, command).unwrap());
        editor.undo();
        assert_eq!(editor.buffer.to_string(), text);
        assert_eq!(editor.selections, carets(&positions));
    }
    let mut editor = Editor::new("abc\n d\nfgh", carets(&[10, 3, 6]));
    for _ in 0..3 {
        editor.apply(
            edit_selections(&editor.buffer, &editor.selections, EditCommand::Backspace).unwrap(),
        );
    }
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "a\n\nf");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "abc\n d\nfgh");
}

#[test]
fn boundary_noop_caret_is_mapped_through_other_edits() {
    let mut buffer = Buffer::new("ab");
    let mut selections = carets(&[2, 0]);
    let transaction = edit_selections(&buffer, &selections, EditCommand::Delete).unwrap();
    apply(&mut buffer, &mut selections, &transaction);
    assert_eq!(buffer.to_string(), "b");
    assert_eq!(selections, carets(&[1, 0]));
}

#[test]
fn non_typing_transaction_with_carets_inside_deleted_graphemes_is_isolated() {
    let mut editor = Editor::new("e\u{301}abcd", carets(&[0, 1]));
    let transaction = Transaction::new(
        vec![
            tempest_text::Change::new(0..3, ""),
            tempest_text::Change::new(3..4, ""),
        ],
        editor.selections.clone(),
        carets(&[0, 2]),
    );
    editor.apply(transaction);
    assert_eq!(editor.buffer.to_string(), "bcd");
    editor.undo();
    assert_eq!(editor.buffer.to_string(), "e\u{301}abcd");
    assert_eq!(editor.selections, carets(&[0, 1]));
}
