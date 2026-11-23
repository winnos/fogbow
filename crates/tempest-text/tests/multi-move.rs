use tempest_text::{Buffer, Movement, Selection, SelectionSet, move_selections};

fn carets(bytes: &[usize]) -> SelectionSet {
    SelectionSet {
        selections: bytes.iter().map(|&byte| Selection::caret(byte)).collect(),
    }
}

#[test]
fn carets_that_meet_at_a_line_start_merge() {
    let buffer = Buffer::new("abc\n def");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[2, 0, 6]),
        Movement::LineStart,
        false,
        &[Some(2), None, Some(2)],
    )
    .unwrap();
    assert_eq!(selections, carets(&[0, 4]));
    assert_eq!(goals, vec![None, None]);
}

#[test]
fn vertical_move_keeps_a_goal_column_per_caret() {
    let buffer = Buffer::new("abcd\nx\n1234\nz\nABCDE");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[3, 9]),
        Movement::Down,
        false,
        &[None, None],
    )
    .unwrap();
    assert_eq!(selections, carets(&[6, 13]));
    assert_eq!(goals, vec![Some(3), Some(2)]);
    let (selections, goals) =
        move_selections(&buffer, &selections, Movement::Down, false, &goals).unwrap();
    assert_eq!(selections, carets(&[10, 16]));
    assert_eq!(goals, vec![Some(3), Some(2)]);
    let (selections, goals) =
        move_selections(&buffer, &selections, Movement::Up, false, &goals).unwrap();
    assert_eq!(selections, carets(&[6, 13]));
    assert_eq!(goals, vec![Some(3), Some(2)]);
    assert!(move_selections(&buffer, &selections, Movement::Up, false, &[]).is_err());
}

#[test]
fn extend_right_grows_every_selection() {
    let buffer = Buffer::new("abc def");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[4, 0]),
        Movement::Right,
        true,
        &[Some(3), Some(2)],
    )
    .unwrap();
    assert_eq!(
        selections,
        SelectionSet {
            selections: vec![
                Selection { anchor: 4, head: 5 },
                Selection { anchor: 0, head: 1 }
            ]
        }
    );
    assert_eq!(goals, vec![None, None]);
}

#[test]
fn document_end_collapses_all_carets_to_one() {
    let buffer = Buffer::new("a b c");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[4, 0, 2]),
        Movement::DocumentEnd,
        false,
        &[None; 3],
    )
    .unwrap();
    assert_eq!(selections, SelectionSet::caret(5));
    assert_eq!(goals, vec![None]);
}

#[test]
fn move_with_the_primary_last_in_document_order_keeps_it_primary() {
    let buffer = Buffer::new("ab cd");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[5, 1, 3]),
        Movement::Left,
        false,
        &[None; 3],
    )
    .unwrap();
    assert_eq!(selections, carets(&[4, 0, 2]));
    assert_eq!(goals, vec![None; 3]);
}

#[test]
fn vertical_merge_keeps_the_primary_goal_column() {
    let buffer = Buffer::new("abcd\nx\n1234");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[4, 2]),
        Movement::Down,
        false,
        &[None, None],
    )
    .unwrap();
    assert_eq!(selections, SelectionSet::caret(6));
    assert_eq!(goals, vec![Some(4)]);
    let (selections, goals) =
        move_selections(&buffer, &selections, Movement::Down, false, &goals).unwrap();
    assert_eq!(selections, SelectionSet::caret(11));
    assert_eq!(goals, vec![Some(4)]);
}

#[test]
fn vertical_merge_keeps_the_surviving_secondary_goal_column() {
    let buffer = Buffer::new("abcdef\nx\n123456\nZZ");
    let (selections, goals) = move_selections(
        &buffer,
        &carets(&[17, 2, 5]),
        Movement::Down,
        false,
        &[None; 3],
    )
    .unwrap();
    assert_eq!(selections, carets(&[17, 8]));
    assert_eq!(goals, vec![Some(1), Some(5)]);
    let (selections, goals) =
        move_selections(&buffer, &selections, Movement::Up, false, &goals).unwrap();
    assert_eq!(selections, carets(&[10, 5]));
    assert_eq!(goals, vec![Some(1), Some(5)]);
}
