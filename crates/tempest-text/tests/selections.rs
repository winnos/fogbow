use tempest_text::{Selection, SelectionSet};

fn set(selections: &[(usize, usize)]) -> SelectionSet {
    SelectionSet {
        selections: selections
            .iter()
            .map(|&(anchor, head)| Selection { anchor, head })
            .collect(),
    }
}

#[test]
fn overlapping_selections_merge_and_keep_the_primary() {
    let mut selections = set(&[(6, 2), (0, 4), (5, 9), (12, 14)]);
    selections.normalize();
    assert_eq!(selections, set(&[(9, 0), (12, 14)]));
    let mut secondary = set(&[(20, 20), (0, 4), (6, 2)]);
    secondary.normalize();
    assert_eq!(secondary, set(&[(20, 20), (6, 0)]));
}

#[test]
fn two_carets_at_one_offset_become_one() {
    let mut selections = set(&[(4, 4), (4, 4), (0, 0)]);
    selections.normalize();
    assert_eq!(selections, set(&[(4, 4), (0, 0)]));
    let mut selections = set(&[(4, 4), (0, 4)]);
    selections.normalize();
    assert_eq!(selections, set(&[(0, 4)]));
}

#[test]
fn touching_non_empty_selections_stay_separate() {
    let mut selections = set(&[(2, 4), (0, 2), (4, 6)]);
    selections.normalize();
    assert_eq!(selections, set(&[(2, 4), (0, 2), (4, 6)]));
}

#[test]
fn added_selection_becomes_primary_and_the_rest_stay_ordered() {
    let mut selections = SelectionSet::caret(8);
    assert!(selections.add_primary(Selection::caret(0)));
    assert!(selections.add_primary(Selection::caret(4)));
    assert_eq!(selections, set(&[(4, 4), (0, 0), (8, 8)]));
    assert_eq!(
        selections.in_document_order().collect::<Vec<_>>(),
        vec![
            (1, Selection::caret(0)),
            (0, Selection::caret(4)),
            (2, Selection::caret(8)),
        ]
    );
    selections.collapse_to_primary();
    assert_eq!(selections, SelectionSet::caret(4));
}

#[test]
fn primary_in_the_middle_of_document_order_stays_at_index_zero() {
    let mut selections = set(&[(4, 4), (8, 8), (0, 0)]);
    selections.normalize();
    assert_eq!(selections, set(&[(4, 4), (0, 0), (8, 8)]));
}

#[test]
fn primary_last_in_document_order_stays_at_index_zero() {
    let mut selections = set(&[(8, 8), (4, 4), (0, 0)]);
    selections.normalize();
    assert_eq!(selections, set(&[(8, 8), (0, 0), (4, 4)]));
}

#[test]
fn removing_the_last_selection_is_refused() {
    let mut selections = set(&[(5, 5), (0, 0), (6, 6), (9, 9)]);
    assert!(selections.remove(0));
    assert_eq!(selections, set(&[(6, 6), (0, 0), (9, 9)]));
    assert!(selections.remove(2));
    assert!(selections.remove(1));
    assert!(!selections.remove(0));
    assert!(!selections.remove(99));
    assert_eq!(selections, SelectionSet::caret(6));
}

#[test]
fn set_stops_growing_at_the_cap() {
    assert_eq!(SelectionSet::MAX, 1000);
    let mut selections = SelectionSet::caret(0);
    for byte in 1..SelectionSet::MAX {
        assert!(selections.add_primary(Selection::caret(byte)));
    }
    let before = selections.clone();
    assert!(!selections.add_primary(Selection::caret(1001)));
    assert_eq!(selections, before);
}
