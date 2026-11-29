use super::*;
use tempest_project::open_file;
fn fixture() -> (tempfile::TempDir, Documents, DocumentKey) {
    let temp = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let path = temp.path().join("node_modules/pkg/index.d.ts");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "declare const n: number;").unwrap();
    let key = DocumentKey::new(path).unwrap();
    (temp, Documents::default(), key)
}
#[test]
fn jump_created_tab_under_node_modules_is_read_only() {
    let (_temp, mut docs, key) = fixture();
    let request = docs.request_navigation(&key).unwrap();
    docs.complete_open(request.id, Ok(open_file(key.path()).unwrap()));
    let doc = docs.active().unwrap();
    assert!(doc.read_only_reason.is_some());
    assert!(doc.server_snapshot().is_some());
    let doc = docs.get_mut(request.id).unwrap();
    assert!(
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(0..0, "x")],
                SelectionSet::caret(0),
                SelectionSet::caret(1)
            ),
            tempest_text::EditKind::Isolated,
            std::time::Duration::ZERO
        )
        .is_err()
    );
    let other = key.path().parent().unwrap().join("my_node_modules.ts");
    std::fs::write(&other, "const n = 1;").unwrap();
    // A component, not an arbitrary substring, determines the rule.
    let normal = _temp.path().join("my_node_modules").join("a.ts");
    std::fs::create_dir_all(normal.parent().unwrap()).unwrap();
    std::fs::write(&normal, "n").unwrap();
    let normal = DocumentKey::new(normal).unwrap();
    let request = docs.request_navigation(&normal).unwrap();
    assert!(docs.get(request.id).unwrap().read_only_reason.is_none());
}
#[test]
fn jump_opened_tab_stays_read_only_after_a_tree_click() {
    let (_temp, mut docs, key) = fixture();
    let request = docs.request_navigation(&key).unwrap();
    docs.complete_open(request.id, Ok(open_file(key.path()).unwrap()));
    assert!(docs.request_open(key.path().into(), None).is_none());
    assert!(docs.active().unwrap().read_only_reason.is_some());
}
#[test]
fn jump_to_open_document_switches_without_duplicate_tab() {
    let (_temp, mut docs, key) = fixture();
    let request = docs.request_open(key.path().into(), None).unwrap();
    docs.complete_open(request.id, Ok(open_file(key.path()).unwrap()));
    docs.request_open(_temp.path().join("other.ts"), None);
    assert!(docs.request_navigation(&key).is_none());
    assert_eq!(docs.active, Some(request.id));
    assert_eq!(docs.tabs.len(), 2);
    assert!(docs.active().unwrap().read_only_reason.is_none());
}
#[test]
fn definition_freshness_tracks_origin_generation_and_intervening_input() {
    let (_temp, mut docs, key) = fixture();
    let req = docs.request_open(key.path().into(), None).unwrap();
    docs.complete_open(req.id, Ok(open_file(key.path()).unwrap()));
    let mut nav = Navigation::default();
    let stamp = nav.request(&docs, 1).unwrap();
    assert!(nav.current(&stamp, &docs, Some(1)));
    assert!(!nav.current(&stamp, &docs, None));
    assert!(!nav.current(&stamp, &docs, Some(2)));
    docs.get_mut(req.id).unwrap().selections = SelectionSet::caret(1);
    assert!(!nav.current(&stamp, &docs, Some(1)));
    docs.get_mut(req.id).unwrap().selections = SelectionSet::caret(0);
    nav.invalidate();
    assert!(!nav.current(&stamp, &docs, Some(1)));
    let newer = nav.request(&docs, 1).unwrap();
    assert!(!nav.current(&stamp, &docs, Some(1)));
    assert!(nav.current(&newer, &docs, Some(1)));
    docs.get_mut(req.id).unwrap().version += 1;
    assert!(!nav.current(&newer, &docs, Some(1)));
}

fn location(key: &DocumentKey, byte: usize) -> Location {
    Location {
        key: key.clone(),
        byte,
    }
}
#[test]
fn back_returns_to_origin_then_forward_returns_to_target() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 4), location(&key, 10));
    assert_eq!(history.target(Direction::Back), Some(&location(&key, 4)));
    history.moved(Direction::Back, Some(location(&key, 12)));
    assert_eq!(
        history.target(Direction::Forward),
        Some(&location(&key, 12))
    );
    history.moved(Direction::Forward, Some(location(&key, 5)));
    assert_eq!(history.target(Direction::Back), Some(&location(&key, 5)));
}
#[test]
fn new_jump_truncates_forward_history() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 0), location(&key, 10));
    history.jumped(location(&key, 11), location(&key, 20));
    history.moved(Direction::Back, None);
    history.jumped(location(&key, 12), location(&key, 30));
    assert!(history.target(Direction::Forward).is_none());
    history.moved(Direction::Back, None);
    assert_eq!(
        history.target(Direction::Forward),
        Some(&location(&key, 30))
    );
    history.moved(Direction::Forward, None);
    assert_eq!(history.target(Direction::Back), Some(&location(&key, 12)));
}
#[test]
fn back_on_empty_stack_is_noop() {
    let mut history = History::default();
    history.moved(Direction::Back, None);
    history.moved(Direction::Forward, None);
    assert!(history.target(Direction::Back).is_none());
    assert!(history.target(Direction::Forward).is_none());
}
#[test]
fn can_go_back_and_forward_follow_the_stack() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    assert!(history.target(Direction::Back).is_none());
    assert!(history.target(Direction::Forward).is_none());
    history.jumped(location(&key, 0), location(&key, 10));
    assert!(history.target(Direction::Back).is_some());
    assert!(history.target(Direction::Forward).is_none());
    history.moved(Direction::Back, None);
    assert!(history.target(Direction::Back).is_none());
    assert!(history.target(Direction::Forward).is_some());
    history.moved(Direction::Forward, None);
    assert!(history.target(Direction::Back).is_some());
    assert!(history.target(Direction::Forward).is_none());
}

#[test]
fn history_anchor_shifts_handle_insert_delete_replace_and_other_documents() {
    let (_temp, _docs, key) = fixture();
    let other_path = _temp.path().join("other.ts");
    std::fs::write(&other_path, "other").unwrap();
    let other = DocumentKey::new(other_path).unwrap();
    let mut history = History::default();
    history.jumped(
        Location {
            key: key.clone(),
            byte: 10,
        },
        Location {
            key: other,
            byte: 10,
        },
    );
    history.edited(&key, &(0..0), &(0..7));
    assert_eq!(history.target(Direction::Back).unwrap().byte, 17);
    history.edited(&key, &(0..7), &(0..0));
    assert_eq!(history.target(Direction::Back).unwrap().byte, 10);
    history.edited(&key, &(8..12), &(8..9));
    assert_eq!(history.target(Direction::Back).unwrap().byte, 8);
    history.moved(Direction::Back, None);
    assert_eq!(history.target(Direction::Forward).unwrap().byte, 10);
}

#[test]
fn edits_on_neighbouring_lines_are_one_location() {
    let (_t, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(80));
    let mut history = History::default();
    history.record_edit(location(&key, buffer.line_to_byte(10)), &buffer);
    history.record_edit(location(&key, buffer.line_to_byte(15)), &buffer);
    assert_eq!(history.edit_locations.len(), 1);
    assert_eq!(history.edit_target().unwrap().byte, buffer.line_to_byte(15));
    history.record_edit(location(&key, buffer.line_to_byte(21)), &buffer);
    assert_eq!(history.edit_locations.len(), 2);
}
#[test]
fn edit_location_shifts_when_text_is_inserted_above_it() {
    let (_t, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new("first\nsecond\nthird");
    let mut history = History::default();
    history.record_edit(location(&key, 15), &buffer);
    history.edited(&key, &(0..0), &(0..5));
    assert_eq!(history.edit_target(), Some(&location(&key, 20)));
    history.edited(&key, &(7..11), &(7..7));
    assert_eq!(history.edit_target(), Some(&location(&key, 16)));
}
#[test]
fn edit_locations_are_capped_at_fifty_and_stop_at_the_oldest() {
    let (_t, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(500));
    let mut history = History::default();
    for row in (0..420).step_by(7) {
        history.record_edit(location(&key, buffer.line_to_byte(row)), &buffer);
    }
    assert_eq!(history.edit_locations.len(), 50);
    for _ in 0..60 {
        history.visited_edit();
    }
    assert_eq!(history.edit_target().unwrap().byte, buffer.line_to_byte(70));
    history.record_edit(location(&key, 0), &buffer);
    assert_eq!(history.edit_target().unwrap().byte, 0);
}

fn recent_entries(history: &History) -> Vec<(usize, bool)> {
    history
        .recent()
        .iter()
        .map(|entry| (entry.location.byte, entry.changed))
        .collect()
}

#[test]
fn recent_jump_records_origin_then_target() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 2), location(&key, 10));
    history.settle_recent(|_| None);
    assert_eq!(recent_entries(&history), [(2, false), (10, false)]);
}

#[test]
fn recent_back_records_both_ends_using_the_live_caret() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 2), location(&key, 10));
    history.moved(Direction::Back, Some(location(&key, 12)));
    history.settle_recent(|_| None);
    assert_eq!(
        recent_entries(&history),
        [(10, false), (12, false), (2, false)]
    );
}

#[test]
fn recent_forward_records_both_ends_using_the_live_caret() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 2), location(&key, 10));
    history.moved(Direction::Back, Some(location(&key, 12)));
    history.moved(Direction::Forward, Some(location(&key, 4)));
    history.settle_recent(|_| None);
    assert_eq!(
        recent_entries(&history),
        [(10, false), (2, false), (4, false), (12, false)]
    );
}

#[test]
fn recent_edit_records_a_changed_location() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new("const number = 3;");
    let mut history = History::default();
    history.record_edit(location(&key, 6), &buffer);
    history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    assert_eq!(recent_entries(&history), [(6, true)]);
}

#[test]
fn recent_plain_caret_motion_records_nothing() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.observe(Some(location(&key, 2)));
    history.settle_recent(|_| None);
    history.observe(Some(location(&key, 17)));
    history.settle_recent(|_| None);
    assert!(history.recent().is_empty());
}

#[test]
fn recent_merge_keeps_the_newer_location_and_either_change_flag() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(30));
    let mut history = History::default();
    history.record_edit(location(&key, buffer.line_to_byte(6)), &buffer);
    history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    history.jumped(
        location(&key, buffer.line_to_byte(20)),
        location(&key, buffer.line_to_byte(11)),
    );
    history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    assert_eq!(recent_entries(&history), [(40, false), (22, true)]);
}

#[test]
fn recent_keeps_locations_six_lines_apart() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(30));
    let mut history = History::default();
    history.jumped(location(&key, 0), location(&key, 12));
    history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    assert_eq!(recent_entries(&history), [(0, false), (12, false)]);
}

#[test]
fn recent_closed_file_only_merges_exact_bytes() {
    let (_temp, _docs, key) = fixture();
    let mut history = History::default();
    history.jumped(location(&key, 2), location(&key, 3));
    history.jumped(location(&key, 3), location(&key, 3));
    history.settle_recent(|_| None);
    assert_eq!(recent_entries(&history), [(2, false), (3, false)]);
}

#[test]
fn recent_visited_limit_evicts_only_the_oldest_visit() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(160));
    let mut history = History::default();
    history.jumped(location(&key, 0), location(&key, 12));
    history.record_edit(location(&key, 24), &buffer);
    for row in (3..27).step_by(2) {
        history.jumped(location(&key, row * 12), location(&key, (row + 1) * 12));
        history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    }
    let expected: Vec<_> = (1..27).map(|row| (row * 12, row == 2)).collect();
    assert_eq!(RECENT_VISITED, 25);
    assert_eq!(recent_entries(&history), expected);
}

#[test]
fn recent_changed_limit_evicts_only_the_oldest_change() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(170));
    let mut history = History::default();
    history.jumped(location(&key, 0), location(&key, 12));
    for row in 2..28 {
        history.record_edit(location(&key, row * 12), &buffer);
        history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));
    }
    let expected: Vec<_> = [0, 1]
        .into_iter()
        .chain(3..28)
        .map(|row| (row * 12, row >= 3))
        .collect();
    assert_eq!(RECENT_CHANGED, 25);
    assert_eq!(recent_entries(&history), expected);
}

#[test]
fn recent_locations_shift_and_collapse_through_edits() {
    let (temp, _docs, key) = fixture();
    let other_path = temp.path().join("other.ts");
    std::fs::write(&other_path, "different file").unwrap();
    let other = DocumentKey::new(other_path).unwrap();
    let mut history = History::default();
    history.jumped(location(&key, 10), location(&other, 10));
    history.settle_recent(|_| None);

    history.edited(&key, &(0..0), &(0..7));
    assert_eq!(recent_entries(&history), [(17, false), (10, false)]);
    history.edited(&key, &(14..19), &(14..15));
    assert_eq!(recent_entries(&history), [(14, false), (10, false)]);
}

#[test]
fn recent_keys_rekey_and_forget_cover_locations_outside_the_other_stacks() {
    let (temp, _docs, key) = fixture();
    let old_path = temp.path().join("old.ts");
    std::fs::write(&old_path, "visited file").unwrap();
    let old = DocumentKey::new(&old_path).unwrap();
    let mut history = History::default();
    history.observe(Some(location(&old, 3)));
    history.observe(Some(location(&key, 1)));
    history.settle_recent(|_| None);
    assert!(history.keys().any(|stored| stored == &old));

    let new_path = temp.path().join("new.ts");
    std::fs::rename(old_path, &new_path).unwrap();
    let new = DocumentKey::new(&new_path).unwrap();
    history.rekey(|stored| (stored == &old).then(|| new.clone()));
    assert_eq!(history.recent()[0].location, location(&new, 3));
    assert!(!history.keys().any(|stored| stored == &old));
    history.forget(&new_path.canonicalize().unwrap());
    assert!(history.recent().is_empty());
    assert!(!history.keys().any(|stored| stored == &new));
}

#[test]
fn recent_rekey_does_not_record_the_old_path_when_the_active_file_is_renamed() {
    let (temp, _docs, key) = fixture();
    let new_path = temp.path().join("renamed.ts");
    let mut history = History::default();
    history.observe(Some(location(&key, 4)));
    std::fs::rename(key.path(), &new_path).unwrap();
    let new = DocumentKey::new(new_path).unwrap();
    history.rekey(|stored| (stored == &key).then(|| new.clone()));
    history.observe(Some(location(&new, 4)));
    history.settle_recent(|_| None);
    assert!(history.recent().is_empty());
}

#[test]
fn recent_removal_adjusts_the_back_cursor_and_removes_matching_edits() {
    let (_temp, _docs, key) = fixture();
    let buffer = tempest_text::Buffer::new(&"x\n".repeat(80));
    let mut history = History::default();
    history.jumped(location(&key, 0), location(&key, 11));
    history.jumped(location(&key, 11), location(&key, 24));
    history.jumped(location(&key, 24), location(&key, 36));
    history.moved(Direction::Back, Some(location(&key, 36)));
    history.record_edit(location(&key, 48), &buffer);
    history.record_edit(location(&key, 12), &buffer);
    history.settle_recent(|place| Some(buffer.byte_to_line(place.byte)));

    let index = history
        .recent()
        .iter()
        .position(|entry| entry.changed && entry.location.byte == 12)
        .unwrap();
    let removed = history
        .remove_recent(index, |place| {
            place.key == key && place.byte.abs_diff(12) <= 1
        })
        .unwrap();
    assert_eq!(removed.location, location(&key, 12));
    assert!(removed.changed);
    assert_eq!(history.target(Direction::Back), Some(&location(&key, 0)));
    assert_eq!(
        history.target(Direction::Forward),
        Some(&location(&key, 36))
    );
    assert_eq!(history.edit_target(), Some(&location(&key, 48)));
    assert!(
        !history
            .recent()
            .iter()
            .any(|entry| entry.location.byte == 12)
    );
}
