use proptest::prelude::*;
use tempest_text::{
    Buffer, EditCommand, Movement, Selection, SelectionSet, edit_transaction, move_selection,
    select_all, word_range_at_offset,
};
use unicode_segmentation::UnicodeSegmentation;

fn moved(buffer: &Buffer, byte: usize, movement: Movement) -> usize {
    move_selection(buffer, Selection::caret(byte), movement, false, None)
        .unwrap()
        .selection
        .head
}

fn edited(text: &str, selection: Selection, command: EditCommand<'_>) -> (String, Selection) {
    let mut buffer = Buffer::new(text);
    let mut selections = SelectionSet {
        selections: vec![selection],
    };
    edit_transaction(&buffer, selection, command)
        .unwrap()
        .apply(&mut buffer, &mut selections)
        .unwrap();
    (buffer.to_string(), selections.selections[0])
}

#[test]
fn move_right_steps_over_grapheme_cluster() {
    let text = "a👩‍💻e\u{301}🇻🇳Z";
    let buffer = Buffer::new(text);
    let boundaries = [0, 1, 12, 15, 23, 24];
    for pair in boundaries.windows(2) {
        assert_eq!(moved(&buffer, pair[0], Movement::Right), pair[1]);
        assert_eq!(moved(&buffer, pair[1], Movement::Left), pair[0]);
    }
    assert_eq!(moved(&buffer, 0, Movement::Left), 0);
    assert_eq!(moved(&buffer, text.len(), Movement::Right), text.len());
}

#[test]
fn word_left_right_boundaries() {
    let buffer = Buffer::new("one_two  tiếng...next");
    for (from, right) in [
        (0, 7),
        (3, 7),
        (7, 16),
        (9, 16),
        (16, 19),
        (19, 23),
        (23, 23),
    ] {
        assert_eq!(moved(&buffer, from, Movement::WordRight), right);
    }
    for (from, left) in [(23, 19), (19, 16), (16, 9), (9, 0), (7, 0), (0, 0)] {
        assert_eq!(moved(&buffer, from, Movement::WordLeft), left);
    }
    let buffer = Buffer::new("x\n\t e\u{301}");
    assert_eq!(moved(&buffer, 1, Movement::WordRight), buffer.len_bytes());
    assert_eq!(moved(&buffer, buffer.len_bytes(), Movement::WordLeft), 4);
}

#[test]
fn up_down_keeps_goal_column() {
    let buffer = Buffer::new("a👩‍💻bc\nx\n1234\n");
    let first = move_selection(&buffer, Selection::caret(13), Movement::Down, false, None).unwrap();
    assert_eq!(first.selection, Selection::caret(16));
    assert_eq!(first.goal_column, Some(3));
    let second = move_selection(
        &buffer,
        first.selection,
        Movement::Down,
        false,
        first.goal_column,
    )
    .unwrap();
    assert_eq!(second.selection, Selection::caret(20));
    let back = move_selection(
        &buffer,
        second.selection,
        Movement::Up,
        false,
        second.goal_column,
    )
    .unwrap();
    assert_eq!(back.selection, first.selection);
    let horizontal = move_selection(
        &buffer,
        back.selection,
        Movement::Left,
        false,
        back.goal_column,
    )
    .unwrap();
    assert_eq!(horizontal.goal_column, None);
    let last = move_selection(
        &buffer,
        second.selection,
        Movement::Down,
        false,
        second.goal_column,
    )
    .unwrap();
    assert_eq!(last.selection.head, buffer.len_bytes());
}

#[test]
fn shift_movement_extends_from_anchor() {
    let buffer = Buffer::new("abc\ndef ghi");
    for movement in [
        Movement::Left,
        Movement::Right,
        Movement::Up,
        Movement::Down,
        Movement::LineStart,
        Movement::LineEnd,
        Movement::WordLeft,
        Movement::WordRight,
        Movement::DocumentStart,
        Movement::DocumentEnd,
    ] {
        let selection = Selection { anchor: 1, head: 6 };
        let result = move_selection(&buffer, selection, movement, true, None).unwrap();
        assert_eq!(result.selection.anchor, 1, "{movement:?}");
        assert_eq!(result.selection.head, moved(&buffer, 6, movement));
    }
    let selection = Selection { anchor: 7, head: 2 };
    assert_eq!(
        move_selection(&buffer, selection, Movement::Left, false, None)
            .unwrap()
            .selection,
        Selection::caret(2)
    );
    assert_eq!(
        move_selection(&buffer, selection, Movement::Right, false, None)
            .unwrap()
            .selection,
        Selection::caret(7)
    );
}

#[test]
fn line_and_document_movements_exclude_lf_and_clear_goal() {
    let buffer = Buffer::new("ab\n\nxyz\n");
    for (from, start, end) in [(0, 0, 2), (2, 0, 2), (3, 3, 3), (5, 4, 7), (8, 8, 8)] {
        assert_eq!(moved(&buffer, from, Movement::LineStart), start);
        assert_eq!(moved(&buffer, from, Movement::LineEnd), end);
        assert_eq!(moved(&buffer, from, Movement::DocumentStart), 0);
        assert_eq!(moved(&buffer, from, Movement::DocumentEnd), 8);
    }
}

#[test]
fn backspace_removes_whole_grapheme() {
    for grapheme in ["e\u{301}", "👩‍💻", "🇻🇳"] {
        let text = format!("a{grapheme}b");
        assert_eq!(
            edited(
                &text,
                Selection::caret(1 + grapheme.len()),
                EditCommand::Backspace
            ),
            ("ab".into(), Selection::caret(1))
        );
        assert_eq!(
            edited(&text, Selection::caret(1), EditCommand::Delete),
            ("ab".into(), Selection::caret(1))
        );
    }
    // A byte-valid programmatic caret inside a cluster still deletes the cluster.
    assert_eq!(
        edited("ae\u{301}b", Selection::caret(2), EditCommand::Backspace).0,
        "ab"
    );
    assert_eq!(
        edited("ae\u{301}b", Selection::caret(2), EditCommand::Delete).0,
        "ab"
    );
    assert_eq!(
        edited("ab", Selection::caret(0), EditCommand::Backspace).0,
        "ab"
    );
    assert_eq!(
        edited("ab", Selection::caret(2), EditCommand::Delete).0,
        "ab"
    );
}

#[test]
fn select_all_selects_whole_buffer() {
    let buffer = Buffer::new("tiếng\n👩‍💻");
    assert_eq!(
        select_all(&buffer),
        Selection {
            anchor: 0,
            head: 19
        }
    );
    assert_eq!(select_all(&Buffer::default()), Selection::caret(0));
}

#[test]
fn delete_word_left_stops_at_word_boundary() {
    let text = "one_two  tiếng...next";
    let buffer = Buffer::new(text);
    for offset in [3, 7, 9, 16, 19, 23] {
        let boundary = moved(&buffer, offset, Movement::WordLeft);
        let expected = format!("{}{}", &text[..boundary], &text[offset..]);
        let (actual, selection) =
            edited(text, Selection::caret(offset), EditCommand::DeleteWordLeft);
        assert_eq!(actual, expected);
        assert_eq!(selection, Selection::caret(boundary));
    }
    let selection = Selection {
        anchor: 16,
        head: 9,
    };
    assert_eq!(
        edited(text, selection, EditCommand::DeleteWordLeft).0,
        "one_two  ...next"
    );
}

#[test]
fn delete_to_line_start_removes_caret_to_line_start() {
    assert_eq!(
        edited(
            "abc\ndef",
            Selection::caret(6),
            EditCommand::DeleteToLineStart
        ),
        ("abc\nf".into(), Selection::caret(4))
    );
    assert_eq!(
        edited(
            "abc\ndef",
            Selection::caret(4),
            EditCommand::DeleteToLineStart
        ),
        ("abcdef".into(), Selection::caret(3))
    );
    assert_eq!(
        edited("abc", Selection::caret(0), EditCommand::DeleteToLineStart).0,
        "abc"
    );
    assert_eq!(
        edited(
            "abc\ndef",
            Selection { anchor: 6, head: 1 },
            EditCommand::DeleteToLineStart
        )
        .0,
        "af"
    );
}

#[test]
fn word_range_at_offset_returns_word_or_separator_run() {
    let buffer = Buffer::new("a_b tiếng  ...👩‍💻!");
    for (byte, expected) in [
        (1, 0..3),
        (4, 4..11),
        (6, 4..11),
        (11, 11..13),
        (13, 13..28),
        (28, 13..28),
    ] {
        assert_eq!(word_range_at_offset(&buffer, byte).unwrap(), expected);
    }
    let combining = Buffer::new("e\u{301}x");
    assert_eq!(word_range_at_offset(&combining, 1).unwrap(), 0..4);
    assert_eq!(word_range_at_offset(&Buffer::default(), 0).unwrap(), 0..0);
}

#[test]
fn insert_and_newline_replace_selection_without_auto_indent() {
    let selected = Selection { anchor: 4, head: 2 };
    assert_eq!(
        edited("  abcd", selected, EditCommand::Newline),
        ("  \ncd".into(), Selection::caret(3))
    );
    assert_eq!(
        edited("  abcd", selected, EditCommand::Insert("\t")),
        ("  \tcd".into(), Selection::caret(3))
    );
    assert_eq!(
        edited("  abcd", selected, EditCommand::Insert("x\r\ny")),
        ("  x\nycd".into(), Selection::caret(5))
    );
    for command in [
        EditCommand::Backspace,
        EditCommand::Delete,
        EditCommand::DeleteWordLeft,
        EditCommand::DeleteToLineStart,
    ] {
        assert_eq!(
            edited("  abcd", selected, command),
            ("  cd".into(), Selection::caret(2))
        );
    }
}

#[test]
fn commands_validate_offsets_and_boundary_edits_are_noops() {
    let buffer = Buffer::new("😀");
    for selection in [Selection::caret(1), Selection::caret(5)] {
        assert!(move_selection(&buffer, selection, Movement::Left, false, None).is_err());
        assert!(edit_transaction(&buffer, selection, EditCommand::Insert("x")).is_err());
        assert!(word_range_at_offset(&buffer, selection.head).is_err());
    }
    let empty = Buffer::default();
    for command in [
        EditCommand::Backspace,
        EditCommand::Delete,
        EditCommand::DeleteWordLeft,
        EditCommand::DeleteToLineStart,
        EditCommand::Insert(""),
    ] {
        assert!(
            edit_transaction(&empty, Selection::caret(0), command)
                .unwrap()
                .changes
                .is_empty()
        );
    }
}

#[test]
fn grapheme_navigation_crosses_rope_chunks_and_requests_context() {
    for text in [
        "x👩‍💻e\u{301}🇻🇳\n".repeat(500),
        format!("a{}b", "\u{301}".repeat(3000)),
    ] {
        let buffer = Buffer::new(&text);
        assert!(buffer.chunks(0..buffer.len_bytes()).unwrap().count() > 1);
        let mut cursor = 0;
        for (start, grapheme) in text.grapheme_indices(true) {
            assert_eq!(cursor, start);
            cursor = moved(&buffer, cursor, Movement::Right);
            assert_eq!(cursor, start + grapheme.len());
            assert_eq!(moved(&buffer, cursor, Movement::Left), start);
        }
        assert_eq!(cursor, buffer.len_bytes());
    }
}

proptest! {
    #[test]
    fn grapheme_movements_and_deletions_match_unicode_string_oracle(
        parts in prop::collection::vec(prop_oneof![Just("a"), Just("e\u{301}"), Just("👩‍💻"), Just("🇻🇳"), Just("\n"), Just(" ")], 0..40)
    ) {
        let text = parts.concat();
        let buffer = Buffer::new(&text);
        for (start, grapheme) in text.grapheme_indices(true) {
            let end = start + grapheme.len();
            prop_assert_eq!(moved(&buffer, start, Movement::Right), end);
            prop_assert_eq!(moved(&buffer, end, Movement::Left), start);
            let expected = format!("{}{}", &text[..start], &text[end..]);
            prop_assert_eq!(edited(&text, Selection::caret(end), EditCommand::Backspace).0, expected.as_str());
            prop_assert_eq!(edited(&text, Selection::caret(start), EditCommand::Delete).0, expected);
        }
    }
}

#[test]
fn caret_moves_and_deletes_over_spacing_mark_clusters() {
    // Extended clusters keep a Devanagari spacing vowel sign with its consonant.
    let text = "कि";
    let buffer = Buffer::new(text);
    assert_eq!(moved(&buffer, 0, Movement::Right), text.len());
    assert_eq!(moved(&buffer, text.len(), Movement::Left), 0);
    let (after, _) = edited(text, Selection::caret(text.len()), EditCommand::Backspace);
    assert_eq!(after, "");
}

#[test]
fn humps_stop_at_element_then_by_in_get_element_by_id() {
    let buffer = Buffer::new("getElementById");
    for (start, end) in [(0, 3), (3, 10), (10, 12), (12, 14)] {
        assert_eq!(moved(&buffer, start, Movement::WordRightHumps), end);
        assert_eq!(moved(&buffer, end, Movement::WordLeftHumps), start);
    }
    let moved = move_selection(
        &buffer,
        Selection::caret(3),
        Movement::WordRightHumps,
        true,
        None,
    )
    .unwrap();
    assert_eq!(
        moved.selection,
        Selection {
            anchor: 3,
            head: 10
        }
    );
    assert_eq!(
        edited(
            "getElementById",
            Selection::caret(10),
            EditCommand::DeleteWordLeftHumps
        )
        .0,
        "getById"
    );
}
#[test]
fn humps_split_html_parser_after_the_capital_run() {
    use tempest_text::word_range_at_offset_with_humps;
    let buffer = Buffer::new("HTMLParser");
    assert_eq!(moved(&buffer, 0, Movement::WordRightHumps), 4);
    assert_eq!(moved(&buffer, 4, Movement::WordRightHumps), 10);
    assert_eq!(
        word_range_at_offset_with_humps(&buffer, 2, true).unwrap(),
        0..4
    );
    assert_eq!(
        word_range_at_offset_with_humps(&buffer, 6, true).unwrap(),
        4..10
    );
}
#[test]
fn humps_stop_at_underscores_and_digits() {
    let buffer = Buffer::new("name_foo42Bar");
    for (start, end) in [(0, 4), (4, 5), (5, 8), (8, 10), (10, 13)] {
        assert_eq!(moved(&buffer, start, Movement::WordRightHumps), end);
        assert_eq!(moved(&buffer, end, Movement::WordLeftHumps), start);
    }
}
#[test]
fn humps_keep_vietnamese_letters_in_one_word() {
    use tempest_text::word_range_at_offset_with_humps;
    for word in ["tiếng", "vie\u{302}\u{323}t"] {
        let buffer = Buffer::new(word);
        assert_eq!(moved(&buffer, 0, Movement::WordRightHumps), word.len());
        assert_eq!(moved(&buffer, word.len(), Movement::WordLeftHumps), 0);
        assert_eq!(
            word_range_at_offset_with_humps(&buffer, 2, true).unwrap(),
            0..word.len()
        );
    }
}
#[test]
fn without_humps_word_movement_is_unchanged() {
    use tempest_text::word_range_at_offset_with_humps;
    let text = "getElement_HTML42Parser";
    let buffer = Buffer::new(text);
    assert_eq!(moved(&buffer, 0, Movement::WordRight), text.len());
    assert_eq!(moved(&buffer, text.len(), Movement::WordLeft), 0);
    assert_eq!(
        word_range_at_offset_with_humps(&buffer, 5, false).unwrap(),
        0..text.len()
    );
    assert_eq!(
        edited(
            text,
            Selection::caret(text.len()),
            EditCommand::DeleteWordLeft
        )
        .0,
        ""
    );
}
#[test]
fn humps_work_across_rope_chunks() {
    use tempest_text::word_range_at_offset_with_humps;
    let prefix = "a".repeat(2000);
    let text = format!("{prefix}Element");
    let buffer = Buffer::new(&text);
    assert!(buffer.chunks(0..prefix.len()).unwrap().count() > 1);
    assert_eq!(moved(&buffer, 0, Movement::WordRightHumps), prefix.len());
    assert_eq!(moved(&buffer, prefix.len(), Movement::WordLeftHumps), 0);
    assert_eq!(
        word_range_at_offset_with_humps(&buffer, 1000, true).unwrap(),
        0..prefix.len()
    );
}
