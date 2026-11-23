use tempest_text::lines::{LineCommand, line_transaction};
use tempest_text::{Buffer, Selection, SelectionSet};

fn run(text: &str, selections: &[Selection], command: LineCommand) -> (String, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let mut set = SelectionSet {
        selections: selections.to_vec(),
    };
    line_transaction(&buffer, &set, command)
        .unwrap()
        .apply(&mut buffer, &mut set)
        .unwrap();
    (buffer.to_string(), set)
}
#[test]
fn deleting_an_empty_only_line_has_no_changes() {
    let buffer = Buffer::new("");
    let set = SelectionSet::caret(0);
    let tx = line_transaction(&buffer, &set, LineCommand::Delete).unwrap();
    assert!(tx.changes.is_empty());
    assert_eq!(tx.selections_after, set);
}
#[test]
fn duplicate_puts_the_copy_below_and_moves_the_caret_into_it() {
    let (text, set) = run("abc\nx", &[Selection::caret(1)], LineCommand::Duplicate);
    assert_eq!(text, "abc\nabc\nx");
    assert_eq!(set, SelectionSet::caret(5));
}
#[test]
fn duplicate_of_a_multi_line_selection_copies_all_its_lines() {
    let selection = Selection { anchor: 1, head: 5 };
    let (text, set) = run("abc\ndef\nx", &[selection], LineCommand::Duplicate);
    assert_eq!(text, "abc\ndef\nabc\ndef\nx");
    assert_eq!(
        set.selections,
        [Selection {
            anchor: 9,
            head: 13
        }]
    );
}
#[test]
fn duplicate_on_the_last_line_without_a_final_newline() {
    let (text, set) = run("a\nbc", &[Selection::caret(3)], LineCommand::Duplicate);
    assert_eq!(text, "a\nbc\nbc");
    assert_eq!(set, SelectionSet::caret(6));
}
#[test]
fn delete_line_at_two_carets_on_one_line_removes_it_once() {
    let (text, set) = run(
        "abcd\nwxyz",
        &[Selection::caret(3), Selection::caret(1)],
        LineCommand::Delete,
    );
    assert_eq!(text, "wxyz");
    assert_eq!(set.selections, [Selection::caret(3), Selection::caret(1)]);
}
#[test]
fn delete_the_only_line_leaves_an_empty_buffer() {
    let (text, set) = run("abc", &[Selection::caret(2)], LineCommand::Delete);
    assert_eq!(text, "");
    assert_eq!(set, SelectionSet::caret(0));
}
#[test]
fn new_line_below_does_not_split_the_line_and_keeps_indent() {
    let (text, set) = run("  abc\nx", &[Selection::caret(3)], LineCommand::NewBelow);
    assert_eq!(text, "  abc\n  \nx");
    assert_eq!(set, SelectionSet::caret(8));
}
#[test]
fn new_line_above_the_first_line() {
    let (text, set) = run("\tabc", &[Selection::caret(2)], LineCommand::NewAbove);
    assert_eq!(text, "\t\n\tabc");
    assert_eq!(set, SelectionSet::caret(1));
}
#[test]
fn delete_adjacent_lines_including_the_unterminated_last_line() {
    let (text, set) = run(
        "a\nb",
        &[Selection::caret(0), Selection::caret(2)],
        LineCommand::Delete,
    );
    assert_eq!(text, "");
    assert_eq!(set, SelectionSet::caret(0));
}
#[test]
fn duplicate_overlapping_line_blocks_only_once_and_preserve_reversed_selections() {
    let (text, set) = run(
        "abc\ndef\nx",
        &[Selection { anchor: 6, head: 2 }, Selection::caret(7)],
        LineCommand::Duplicate,
    );
    assert_eq!(text, "abc\ndef\nabc\ndef\nx");
    assert_eq!(
        set.selections[0],
        Selection {
            anchor: 14,
            head: 10
        }
    );
}

#[test]
fn move_down_swaps_with_the_next_line_and_keeps_the_selection() {
    let (text, set) = run(
        "abc\ndef\nx",
        &[Selection { anchor: 2, head: 0 }],
        LineCommand::MoveDown,
    );
    assert_eq!(text, "def\nabc\nx");
    assert_eq!(set.selections, [Selection { anchor: 6, head: 4 }]);
}
#[test]
fn move_up_at_the_first_line_changes_nothing() {
    let (text, set) = run("abc\ndef", &[Selection::caret(1)], LineCommand::MoveUp);
    assert_eq!(text, "abc\ndef");
    assert_eq!(set, SelectionSet::caret(1));
}
#[test]
fn two_carets_on_adjacent_lines_move_as_one_block() {
    let (text, set) = run(
        "a\nb\nc\nd",
        &[Selection::caret(2), Selection::caret(0)],
        LineCommand::MoveDown,
    );
    assert_eq!(text, "c\na\nb\nd");
    assert_eq!(set.selections, [Selection::caret(4), Selection::caret(2)]);
}
#[test]
fn move_down_into_a_last_line_without_a_final_newline() {
    let (text, set) = run(
        "abc\nx",
        &[Selection { anchor: 0, head: 3 }],
        LineCommand::MoveDown,
    );
    assert_eq!(text, "x\nabc");
    assert_eq!(set.selections, [Selection { anchor: 2, head: 5 }]);
}
#[test]
fn move_separate_blocks_preserves_blank_lines_and_the_final_line_break() {
    let (text, set) = run(
        "a\n\nb\nccc\nd\n",
        &[Selection::caret(3), Selection::caret(0)],
        LineCommand::MoveDown,
    );
    assert_eq!(text, "\na\nccc\nb\nd\n");
    assert_eq!(set.selections, [Selection::caret(7), Selection::caret(1)]);
}

#[test]
fn indent_and_outdent_shared_lines_only_once() {
    use tempest_text::lines::indent_transaction;
    let mut buffer = Buffer::new("abc\ndef\nghi");
    let mut set = SelectionSet {
        selections: vec![
            Selection { anchor: 0, head: 5 },
            Selection {
                anchor: 6,
                head: 10,
            },
        ],
    };
    indent_transaction(&buffer, &set, 4, true, false)
        .unwrap()
        .apply(&mut buffer, &mut set)
        .unwrap();
    assert_eq!(buffer.to_string(), "    abc\n    def\n    ghi");
    indent_transaction(&buffer, &set, 4, true, true)
        .unwrap()
        .apply(&mut buffer, &mut set)
        .unwrap();
    assert_eq!(buffer.to_string(), "abc\ndef\nghi");
}

fn comments(text: &str, set: &SelectionSet) -> (String, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let mut after = set.clone();
    tempest_text::lines::toggle_line_comments(&buffer, set, "//", |_| false)
        .unwrap()
        .apply(&mut buffer, &mut after)
        .unwrap();
    (buffer.to_string(), after)
}
#[test]
fn three_selected_lines_gain_line_comments_at_the_block_indent() {
    let source = "  a\n    b\n  c";
    let set = SelectionSet {
        selections: vec![Selection {
            anchor: 0,
            head: source.len(),
        }],
    };
    assert_eq!(comments(source, &set).0, "  // a\n  //   b\n  // c");
}
#[test]
fn toggling_again_restores_the_original_text() {
    let source = "  a\n    b\n  c";
    let original = SelectionSet {
        selections: vec![Selection {
            anchor: 0,
            head: source.len(),
        }],
    };
    let (text, set) = comments(source, &original);
    assert_eq!(comments(&text, &set), (source.into(), original));
}
#[test]
fn mixed_block_is_commented_not_uncommented() {
    let source = "// a\nb";
    let set = SelectionSet {
        selections: vec![Selection {
            anchor: 0,
            head: source.len(),
        }],
    };
    assert_eq!(comments(source, &set).0, "// // a\n// b");
}
#[test]
fn blank_lines_are_skipped() {
    let source = "a\n \n\nb";
    let set = SelectionSet {
        selections: vec![Selection {
            anchor: 0,
            head: source.len(),
        }],
    };
    assert_eq!(comments(source, &set).0, "// a\n \n\n// b");
}

fn block_comments(text: &str, selection: Selection) -> (String, SelectionSet) {
    let mut buffer = Buffer::new(text);
    let mut set = SelectionSet {
        selections: vec![selection],
    };
    tempest_text::lines::toggle_block_comments(&buffer, &set, "/*", "*/", |_| false)
        .unwrap()
        .apply(&mut buffer, &mut set)
        .unwrap();
    (buffer.to_string(), set)
}
#[test]
fn block_comment_wrap_preserves_backward_selection_and_unwraps_from_inside() {
    let original = Selection { anchor: 3, head: 0 };
    let (text, set) = block_comments("abc", original);
    assert_eq!(text, "/* abc */");
    assert_eq!(set.selections[0], Selection { anchor: 6, head: 3 });
    assert_eq!(
        block_comments(&text, set.selections[0]),
        (
            "abc".into(),
            SelectionSet {
                selections: vec![original]
            }
        )
    );
}
#[test]
fn block_comment_unwraps_exact_unspaced_wrappers() {
    assert_eq!(
        block_comments("/*abc*/", Selection { anchor: 0, head: 7 }).0,
        "abc"
    );
    assert_eq!(
        block_comments("{/*abc*/}", Selection { anchor: 0, head: 9 }).0,
        "abc"
    );
}

#[test]
fn reindent_changes_only_touched_line_prefixes() {
    let source = "  {\n x(); \n      }\n";
    let mut buffer = Buffer::new(source);
    let mut set = SelectionSet::caret(5);
    let levels = tempest_text::lines::fallback_indent_levels(&buffer);
    tempest_text::lines::reindent_transaction(&buffer, &set, 4, true, |row| Some(levels[row]))
        .unwrap()
        .apply(&mut buffer, &mut set)
        .unwrap();
    assert_eq!(buffer.to_string(), "  {\n    x(); \n      }\n");
    assert_eq!(set, SelectionSet::caret(8));
}
