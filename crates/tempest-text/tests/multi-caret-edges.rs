use std::time::Duration;

use tempest_text::lines::{
    LineCommand, indent_transaction, line_transaction, toggle_line_comments,
};
use tempest_text::{
    Buffer, EditCommand, EditKind, Movement, Selection, SelectionSet, Transaction, UndoHistory,
    edit_selections, move_selections,
};
use unicode_segmentation::UnicodeSegmentation;

fn set(selections: &[Selection]) -> SelectionSet {
    SelectionSet {
        selections: selections.to_vec(),
    }
}

fn carets(bytes: &[usize]) -> SelectionSet {
    set(&bytes
        .iter()
        .map(|&byte| Selection::caret(byte))
        .collect::<Vec<_>>())
}

fn apply(buffer: &mut Buffer, selections: &mut SelectionSet, transaction: Transaction) {
    transaction.apply(buffer, selections).unwrap();
}

fn edit(text: &str, selections: SelectionSet, command: EditCommand<'_>) -> (Buffer, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let mut selections = selections;
    let tx = edit_selections(&buffer, &selections, command).unwrap();
    apply(&mut buffer, &mut selections, tx);
    (buffer, selections)
}

fn lines(text: &str, selections: &[Selection], command: LineCommand) -> (Buffer, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let mut selections = set(selections);
    let tx = line_transaction(&buffer, &selections, command).unwrap();
    apply(&mut buffer, &mut selections, tx);
    (buffer, selections)
}

fn on_grapheme_boundary(buffer: &Buffer, byte: usize) -> bool {
    let text = buffer.to_string();
    byte == text.len() || text.grapheme_indices(true).any(|(start, _)| start == byte)
}

#[test]
fn carets_that_delete_into_each_other_merge_into_one() {
    let (buffer, selections) = edit("ab", carets(&[2, 1]), EditCommand::Backspace);
    assert_eq!(buffer.to_string(), "");
    assert_eq!(selections, SelectionSet::caret(0));
}

#[test]
fn carets_that_meet_after_delete_forward_merge_into_one() {
    let (buffer, selections) = edit("abc", carets(&[0, 1]), EditCommand::Delete);
    assert_eq!(buffer.to_string(), "c");
    assert_eq!(selections, SelectionSet::caret(0));
}

#[test]
fn backspace_at_the_file_start_is_a_noop_beside_real_deletions() {
    let (buffer, selections) = edit("abc", carets(&[0, 2]), EditCommand::Backspace);
    assert_eq!(buffer.to_string(), "ac");
    assert_eq!(selections, carets(&[0, 1]));
}

#[test]
fn delete_at_the_file_end_is_a_noop_beside_real_deletions() {
    let (buffer, selections) = edit("abc", carets(&[3, 1]), EditCommand::Delete);
    assert_eq!(buffer.to_string(), "ac");
    assert_eq!(selections, carets(&[2, 1]));
}

#[test]
fn typing_on_empty_lines_and_at_both_file_ends() {
    let (buffer, selections) = edit("\n\n", carets(&[2, 0, 1]), EditCommand::Insert("x"));
    assert_eq!(buffer.to_string(), "x\nx\nx");
    assert_eq!(selections, carets(&[5, 1, 3]));
}

#[test]
fn backspace_on_empty_lines_joins_each_with_the_line_above() {
    let (buffer, selections) = edit("a\n\n\nb", carets(&[2, 3]), EditCommand::Backspace);
    assert_eq!(buffer.to_string(), "a\nb");
    assert_eq!(selections, SelectionSet::caret(1));
}

#[test]
fn backspace_removes_one_whole_grapheme_at_every_caret() {
    // Emoji with a skin-tone modifier, a combining accent and a wide CJK character.
    let text = "a\u{1F44D}\u{1F3FD}\ne\u{301}\n\u{4E2D}";
    let ends = [
        "a\u{1F44D}\u{1F3FD}".len(),
        "a\u{1F44D}\u{1F3FD}\ne\u{301}".len(),
        text.len(),
    ];
    let (buffer, selections) = edit(text, carets(&ends), EditCommand::Backspace);
    assert_eq!(buffer.to_string(), "a\n\n");
    assert_eq!(selections, carets(&[1, 2, 3]));
}

#[test]
fn typing_after_wide_and_combining_characters_keeps_every_cluster_whole() {
    let text = "e\u{301}|\u{1F600}|";
    let at = [text.find('|').unwrap(), text.rfind('|').unwrap()];
    let (buffer, selections) = edit(text, carets(&at), EditCommand::Insert("x"));
    assert_eq!(buffer.to_string(), "e\u{301}x|\u{1F600}x|");
    for selection in &selections.selections {
        assert!(on_grapheme_boundary(&buffer, selection.head));
    }
}

#[test]
fn horizontal_moves_step_over_whole_clusters_at_every_caret() {
    let text = "\u{1F44D}\u{1F3FD}x\ne\u{301}y";
    let buffer = Buffer::new(text);
    let selections = carets(&[0, "\u{1F44D}\u{1F3FD}x\n".len()]);
    let (moved, _) =
        move_selections(&buffer, &selections, Movement::Right, false, &[None, None]).unwrap();
    assert_eq!(
        moved,
        carets(&[
            "\u{1F44D}\u{1F3FD}".len(),
            "\u{1F44D}\u{1F3FD}x\ne\u{301}".len()
        ])
    );
    let (back, _) = move_selections(&buffer, &moved, Movement::Left, false, &[None, None]).unwrap();
    assert_eq!(back, selections);
}

#[test]
fn vertical_move_counts_columns_in_graphemes_not_bytes() {
    // Column two on the first line lands after the emoji cluster on the second.
    let text = "ab\n\u{1F44D}\u{1F3FD}c";
    let buffer = Buffer::new(text);
    let (moved, _) =
        move_selections(&buffer, &carets(&[2]), Movement::Down, false, &[None]).unwrap();
    assert_eq!(moved, carets(&[text.len()]));
    let (moved, _) =
        move_selections(&buffer, &carets(&[1]), Movement::Down, false, &[None]).unwrap();
    assert_eq!(moved, carets(&["ab\n\u{1F44D}\u{1F3FD}".len()]));
}

#[test]
fn crlf_file_keeps_crlf_after_multi_caret_typing_and_newlines() {
    let mut buffer = Buffer::new("a\r\nb\r\n");
    let mut selections = carets(&[1, 3]);
    let tx = edit_selections(&buffer, &selections, EditCommand::Newline).unwrap();
    apply(&mut buffer, &mut selections, tx);
    let tx = edit_selections(&buffer, &selections, EditCommand::Insert("x\r\ny")).unwrap();
    apply(&mut buffer, &mut selections, tx);
    assert_eq!(buffer.to_string(), "a\nx\ny\nb\nx\ny\n");
    assert_eq!(buffer.serialize(), "a\r\nx\r\ny\r\nb\r\nx\r\ny\r\n");
    assert_eq!(selections, carets(&[5, 11]));
}

#[test]
fn crlf_file_moves_and_duplicates_lines_without_stray_carriage_returns() {
    let (buffer, selections) = lines("a\r\nb\r\nc", &[Selection::caret(2)], LineCommand::MoveUp);
    assert_eq!(buffer.serialize(), "b\r\na\r\nc");
    assert_eq!(selections, SelectionSet::caret(0));
    let (buffer, _) = lines("a\r\nb", &[Selection::caret(2)], LineCommand::Duplicate);
    assert_eq!(buffer.serialize(), "a\r\nb\r\nb");
}

#[test]
fn undo_and_redo_of_one_transaction_restore_mixed_selections_and_the_primary() {
    // A backward selection, a forward selection and a caret, primary last in the file.
    let before = set(&[
        Selection::caret(10),
        Selection { anchor: 3, head: 0 },
        Selection { anchor: 4, head: 7 },
    ]);
    let mut buffer = Buffer::new("abc def ghi");
    let mut selections = before.clone();
    let mut history = UndoHistory::new(Duration::from_millis(500));
    let tx = edit_selections(&buffer, &selections, EditCommand::Insert("Z")).unwrap();
    history
        .apply(
            &tx,
            &mut buffer,
            &mut selections,
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    assert_eq!(buffer.to_string(), "Z Z ghZi");
    let after = selections.clone();
    history.undo(&mut buffer, &mut selections).unwrap();
    assert_eq!(buffer.to_string(), "abc def ghi");
    assert_eq!(selections, before);
    history.redo(&mut buffer, &mut selections).unwrap();
    assert_eq!(buffer.to_string(), "Z Z ghZi");
    assert_eq!(selections, after);
    history.undo(&mut buffer, &mut selections).unwrap();
    assert_eq!(selections, before);
}

#[test]
fn undo_of_carets_that_merged_brings_every_caret_back() {
    let before = carets(&[2, 1]);
    let mut buffer = Buffer::new("ab");
    let mut selections = before.clone();
    let mut history = UndoHistory::new(Duration::from_millis(500));
    let tx = edit_selections(&buffer, &selections, EditCommand::Backspace).unwrap();
    history
        .apply(
            &tx,
            &mut buffer,
            &mut selections,
            EditKind::Typing,
            Duration::ZERO,
        )
        .unwrap();
    assert_eq!(selections.selections.len(), 1);
    history.undo(&mut buffer, &mut selections).unwrap();
    assert_eq!(buffer.to_string(), "ab");
    assert_eq!(selections, before);
}

#[test]
fn move_up_of_the_last_line_without_a_final_newline() {
    let (buffer, selections) = lines("a\nb\nlast", &[Selection::caret(6)], LineCommand::MoveUp);
    assert_eq!(buffer.to_string(), "a\nlast\nb");
    assert_eq!(selections, SelectionSet::caret(4));
}

#[test]
fn move_down_of_the_last_line_and_up_of_the_first_change_nothing() {
    for (selection, command) in [
        (Selection::caret(4), LineCommand::MoveDown),
        (Selection::caret(1), LineCommand::MoveUp),
    ] {
        let (buffer, selections) = lines("ab\ncd", &[selection], command);
        assert_eq!(buffer.to_string(), "ab\ncd");
        assert_eq!(selections, set(&[selection]));
    }
}

#[test]
fn move_down_with_the_caret_on_the_virtual_last_row_changes_nothing() {
    let (buffer, selections) = lines("a\nb\n", &[Selection::caret(4)], LineCommand::MoveDown);
    assert_eq!(buffer.to_string(), "a\nb\n");
    assert_eq!(selections, SelectionSet::caret(4));
}

#[test]
fn move_lines_in_a_single_line_or_empty_file_changes_nothing() {
    for text in ["", "only"] {
        for command in [LineCommand::MoveUp, LineCommand::MoveDown] {
            let (buffer, _) = lines(text, &[Selection::caret(0)], command);
            assert_eq!(buffer.to_string(), text);
        }
    }
}

#[test]
fn two_selections_on_the_same_line_move_it_once_and_keep_both() {
    let (buffer, selections) = lines(
        "one\ntwo\nthree",
        &[Selection { anchor: 4, head: 5 }, Selection::caret(7)],
        LineCommand::MoveUp,
    );
    assert_eq!(buffer.to_string(), "two\none\nthree");
    assert_eq!(
        selections,
        set(&[Selection { anchor: 0, head: 1 }, Selection::caret(3)])
    );
    let (buffer, selections) = lines(
        "one\ntwo\nthree",
        &[Selection::caret(1), Selection::caret(2)],
        LineCommand::MoveDown,
    );
    assert_eq!(buffer.to_string(), "two\none\nthree");
    assert_eq!(selections, carets(&[5, 6]));
}

#[test]
fn moving_a_block_whose_neighbour_is_another_block_moves_them_together() {
    // Rows 1 and 2 are adjacent blocks; moving up must not swap them with each other.
    let (buffer, selections) = lines(
        "a\nb\nc\nd",
        &[Selection::caret(2), Selection::caret(4)],
        LineCommand::MoveUp,
    );
    assert_eq!(buffer.to_string(), "b\nc\na\nd");
    assert_eq!(selections, carets(&[0, 2]));
}

#[test]
fn delete_line_puts_the_caret_on_a_grapheme_boundary_of_the_next_line() {
    // The caret is at char column one; the next line's first cluster is two chars.
    let (buffer, selections) = lines("ab\ne\u{301}x", &[Selection::caret(1)], LineCommand::Delete);
    assert_eq!(buffer.to_string(), "e\u{301}x");
    assert!(
        on_grapheme_boundary(&buffer, selections.selections[0].head),
        "caret at byte {} splits a cluster",
        selections.selections[0].head
    );
}

#[test]
fn delete_line_keeps_the_grapheme_column_when_the_deleted_line_has_clusters() {
    let (buffer, selections) = lines(
        "e\u{301}b\nxyz",
        &[Selection::caret(3)],
        LineCommand::Delete,
    );
    assert_eq!(buffer.to_string(), "xyz");
    assert_eq!(selections, SelectionSet::caret(1));
}

#[test]
fn duplicate_and_new_line_in_an_empty_buffer() {
    let (buffer, selections) = lines("", &[Selection::caret(0)], LineCommand::Duplicate);
    assert_eq!(buffer.to_string(), "\n");
    assert_eq!(selections, SelectionSet::caret(1));
    let (buffer, selections) = lines("", &[Selection::caret(0)], LineCommand::NewBelow);
    assert_eq!(buffer.to_string(), "\n");
    assert_eq!(selections, SelectionSet::caret(1));
}

#[test]
fn delete_line_at_carets_on_the_first_and_last_lines() {
    let (buffer, selections) = lines(
        "first\nmid\nlast",
        &[Selection::caret(12), Selection::caret(1)],
        LineCommand::Delete,
    );
    assert_eq!(buffer.to_string(), "mid");
    // Each caret keeps its own column on the surviving line.
    assert_eq!(selections, carets(&[2, 1]));
}

fn comment(text: &str, selections: &[Selection]) -> String {
    let mut buffer = Buffer::new(text);
    let mut selections = set(selections);
    let tx = toggle_line_comments(&buffer, &selections, "//", |_| false).unwrap();
    apply(&mut buffer, &mut selections, tx);
    buffer.to_string()
}

#[test]
fn only_blank_lines_selected_toggle_comment_changes_nothing() {
    assert_eq!(
        comment("a\n\n  \nb", &[Selection { anchor: 2, head: 5 }]),
        "a\n\n  \nb"
    );
}

#[test]
fn uncommenting_keeps_blank_lines_and_strips_markers_without_a_space() {
    assert_eq!(
        comment(
            "  //a\n\n  // b",
            &[Selection {
                anchor: 0,
                head: 13
            }]
        ),
        "  a\n\n  b"
    );
}

#[test]
fn separate_carets_toggle_each_line_by_its_own_state() {
    assert_eq!(
        comment("// a\nb\n// c", &[Selection::caret(0), Selection::caret(9)]),
        "a\nb\nc"
    );
    assert_eq!(
        comment("// a\nb", &[Selection::caret(0), Selection::caret(5)]),
        "a\n// b"
    );
}

#[test]
fn tab_at_a_caret_on_an_empty_line_inserts_one_unit() {
    let mut buffer = Buffer::new("a\n\nb");
    let mut selections = carets(&[2]);
    let tx = indent_transaction(&buffer, &selections, 4, true, false).unwrap();
    apply(&mut buffer, &mut selections, tx);
    assert_eq!(buffer.to_string(), "a\n    \nb");
    assert_eq!(selections, carets(&[6]));
}

#[test]
fn outdent_on_a_line_with_a_tab_then_spaces_removes_only_the_tab() {
    let mut buffer = Buffer::new("\t  x");
    let mut selections = carets(&[4]);
    let tx = indent_transaction(&buffer, &selections, 4, true, true).unwrap();
    apply(&mut buffer, &mut selections, tx);
    assert_eq!(buffer.to_string(), "  x");
    assert_eq!(selections, carets(&[3]));
}

#[test]
fn outdent_with_a_selection_starting_inside_the_removed_indent() {
    let mut buffer = Buffer::new("    ab\n    cd");
    let mut selections = set(&[Selection { anchor: 2, head: 9 }]);
    let tx = indent_transaction(&buffer, &selections, 4, true, true).unwrap();
    apply(&mut buffer, &mut selections, tx);
    assert_eq!(buffer.to_string(), "ab\ncd");
    assert_eq!(selections, set(&[Selection { anchor: 0, head: 3 }]));
}

#[test]
fn uncommenting_an_empty_jsx_comment_merges_marker_removals() {
    for wrapper in ["{/* */}", "{/**/}", "{/*  */}"] {
        let mut buffer = Buffer::new(&format!("  {wrapper}\n"));
        let mut selections = SelectionSet::caret(2);
        tempest_text::lines::toggle_line_comments(&buffer, &selections, "//", |_| true)
            .unwrap()
            .apply(&mut buffer, &mut selections)
            .unwrap();
        assert_eq!(buffer.to_string(), "  \n", "{wrapper}");
        assert_eq!(selections, SelectionSet::caret(2));
    }
}
