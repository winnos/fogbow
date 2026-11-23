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
