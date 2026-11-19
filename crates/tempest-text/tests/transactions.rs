use proptest::prelude::*;
use tempest_text::{Buffer, BytePoint, Change, Selection, SelectionSet, Transaction};

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => any::<char>().prop_filter("LF text", |c| *c != '\r'),
            2 => Just('\n'), 1 => Just('😀'), 1 => Just('\u{301}'), 1 => Just('ệ'),
        ],
        0..24,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

fn case(parts: Vec<(String, String, String)>, suffix: String) -> (Buffer, Transaction, String) {
    let mut original = String::new();
    let mut expected = String::new();
    let mut changes = Vec::new();
    for (gap, deleted, inserted) in parts {
        original.push_str(&gap);
        expected.push_str(&gap);
        let start = original.len();
        original.push_str(&deleted);
        expected.push_str(&inserted);
        changes.push(Change::new(start..original.len(), inserted));
    }
    original.push_str(&suffix);
    expected.push_str(&suffix);
    let before = SelectionSet {
        selections: vec![
            Selection {
                anchor: original.len(),
                head: 0,
            },
            Selection::caret(original.len()),
        ],
    };
    let after = SelectionSet {
        selections: vec![
            Selection::caret(expected.len()),
            Selection {
                anchor: 0,
                head: expected.len(),
            },
        ],
    };
    (
        Buffer::new(&original),
        Transaction::new(changes, before, after),
        expected,
    )
}

fn point(text: &str, byte: usize) -> BytePoint {
    let prefix = &text[..byte];
    BytePoint {
        row: prefix.bytes().filter(|b| *b == b'\n').count(),
        column: prefix.rfind('\n').map_or(byte, |index| byte - index - 1),
    }
}

proptest! {
    #[test]
    fn apply_then_invert_restores_text_and_selections(
        parts in prop::collection::vec((text(), text(), text()), 0..12), suffix in text()
    ) {
        let (mut buffer, transaction, expected) = case(parts, suffix);
        let original = buffer.serialize();
        let mut selections = transaction.selections_before.clone();
        let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
        prop_assert_eq!(buffer.to_string(), expected.as_str());
        prop_assert_eq!(&selections, &transaction.selections_after);
        let reversed = applied.invert().apply(&mut buffer, &mut selections).unwrap();
        prop_assert_eq!(buffer.serialize(), original.as_str());
        prop_assert_eq!(&selections, &transaction.selections_before);
        reversed.invert().apply(&mut buffer, &mut selections).unwrap();
        prop_assert_eq!(buffer.to_string(), expected);
        prop_assert_eq!(&selections, &transaction.selections_after);
    }

    #[test]
    fn sequential_edits_replayed_on_pre_snapshot_yield_post_text(
        parts in prop::collection::vec((text(), text(), text()), 1..12), suffix in text()
    ) {
        let (mut buffer, transaction, expected) = case(parts, suffix);
        let original = buffer.to_string();
        let mut selections = transaction.selections_before.clone();
        let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
        prop_assert_eq!(applied.before.to_string(), original.as_str());
        let mut replay = applied.before.to_string();
        for edit in &applied.edits {
            prop_assert_eq!(edit.start_position, point(&replay, edit.old_range.start));
            prop_assert_eq!(edit.old_end_position, point(&replay, edit.old_range.end));
            prop_assert_eq!(&replay[edit.old_range.clone()], &edit.deleted_text);
            prop_assert_eq!(edit.new_range.start, edit.old_range.start);
            prop_assert_eq!(edit.new_range.len(), edit.inserted_text.len());
            replay.replace_range(edit.old_range.clone(), &edit.inserted_text);
            prop_assert_eq!(edit.new_end_position, point(&replay, edit.new_range.end));
        }
        prop_assert_eq!(replay, expected);
        buffer.insert(0, "more").unwrap();
        prop_assert_eq!(applied.before.to_string(), original);
    }
}

#[test]
fn multi_change_transaction_applies_all_ranges() {
    let mut buffer = Buffer::new("ab\n😀cd\nend");
    let mut selections = SelectionSet::default();
    let transaction = Transaction::new(
        vec![
            Change::new(0..2, "đầu\nx"),
            Change::new(3..7, "中"),
            Change::new(10..13, "fin"),
        ],
        selections.clone(),
        SelectionSet::caret(0),
    );
    let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
    assert_eq!(buffer.to_string(), "đầu\nx\n中cd\nfin");
    applied
        .invert()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    assert_eq!(buffer.to_string(), "ab\n😀cd\nend");
}

#[test]
fn out_of_bounds_or_overlapping_change_is_rejected() {
    let mut buffer = Buffer::new("a😀bc");
    let mut selections = SelectionSet::default();
    let cases = [
        vec![Change::new(0..1, "x"), Change::new(5..99, "y")],
        vec![Change::new(0..5, "x"), Change::new(1..5, "y")],
        vec![Change::new(5..6, "x"), Change::new(0..1, "y")],
        vec![Change::new(2..5, "x")],
        vec![Change::new(5..1, "x")],
    ];
    for changes in cases {
        let transaction = Transaction::new(changes, selections.clone(), SelectionSet::caret(0));
        assert!(transaction.apply(&mut buffer, &mut selections).is_err());
        assert_eq!(buffer.to_string(), "a😀bc");
        assert_eq!(selections, SelectionSet::default());
    }
}

#[test]
fn applied_edit_points_match_text_at_time_of_each_edit() {
    let mut buffer = Buffer::new("a😀\nb\nc");
    let mut selections = SelectionSet::default();
    let transaction = Transaction::new(
        vec![Change::new(1..5, "中\nZ"), Change::new(6..8, "ế")],
        selections.clone(),
        SelectionSet::caret(0),
    );
    let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
    assert_eq!(
        applied.edits[0].start_position,
        BytePoint { row: 0, column: 1 }
    );
    assert_eq!(
        applied.edits[0].old_end_position,
        BytePoint { row: 0, column: 5 }
    );
    assert_eq!(
        applied.edits[0].new_end_position,
        BytePoint { row: 1, column: 1 }
    );
    assert_eq!(applied.edits[1].old_range, 7..9);
    assert_eq!(
        applied.edits[1].start_position,
        BytePoint { row: 2, column: 0 }
    );
    assert_eq!(
        applied.edits[1].old_end_position,
        BytePoint { row: 3, column: 0 }
    );
    assert_eq!(
        applied.edits[1].new_end_position,
        BytePoint { row: 2, column: 3 }
    );
    assert_eq!(buffer.to_string(), "a中\nZ\nếc");
}

#[test]
fn invalid_or_stale_selections_leave_the_document_untouched() {
    let mut buffer = Buffer::new("😀");
    let mut selections = SelectionSet::default();
    for after in [
        SelectionSet::caret(99),
        SelectionSet::caret(2),
        SelectionSet { selections: vec![] },
    ] {
        let transaction = Transaction::new(vec![Change::new(0..0, "a")], selections.clone(), after);
        assert!(transaction.apply(&mut buffer, &mut selections).is_err());
        assert_eq!(buffer.to_string(), "😀");
        assert_eq!(selections, SelectionSet::default());
    }
    let transaction = Transaction::new(vec![], SelectionSet::caret(4), SelectionSet::caret(0));
    assert!(transaction.apply(&mut buffer, &mut selections).is_err());
}

#[test]
fn same_offset_insertions_and_adjacent_deletions_invert_in_order() {
    let mut buffer = Buffer::new("xy");
    let mut selections = SelectionSet::default();
    let transaction = Transaction::new(
        vec![
            Change::new(0..0, "a"),
            Change::new(0..0, "😀"),
            Change::new(0..1, "z"),
            Change::new(1..2, ""),
        ],
        selections.clone(),
        SelectionSet::caret(0),
    );
    let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
    assert_eq!(buffer.to_string(), "a😀z");
    applied
        .invert()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    assert_eq!(buffer.to_string(), "xy");
}

#[test]
fn crlf_insertion_normalises_and_inverse_preserves_exact_deleted_bytes() {
    let mut buffer = Buffer::new("a\r\nb");
    let mut selections = SelectionSet::default();
    let transaction = Transaction::new(
        vec![Change::new(0..1, "x\r\ny")],
        selections.clone(),
        SelectionSet::caret(0),
    );
    let applied = transaction.apply(&mut buffer, &mut selections).unwrap();
    assert_eq!(applied.edits[0].inserted_text, "x\ny");
    assert_eq!(buffer.serialize(), "x\r\ny\r\nb");
    applied
        .invert()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    assert_eq!(buffer.serialize(), "a\r\nb");

    let mut buffer = Buffer::new("\rX\n");
    let remove = Transaction::new(
        vec![Change::new(1..2, "")],
        selections.clone(),
        selections.clone(),
    );
    remove.apply(&mut buffer, &mut selections).unwrap();
    let remove = Transaction::new(
        vec![Change::new(0..2, "")],
        selections.clone(),
        selections.clone(),
    );
    let removed = remove.apply(&mut buffer, &mut selections).unwrap();
    removed
        .invert()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    assert_eq!(buffer.to_string(), "\r\n");
}
