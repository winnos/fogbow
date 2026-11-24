use super::{Project, line};
use std::{fs, path::Path};
use tempest_bookmarks::{AnchorState, BookmarkStore, Target};

const FILE: &str = "main.ts";

fn anchored(text: &str, row: usize) -> (Project, BookmarkStore) {
    let project = Project::new();
    let mut store = project.open();
    store.add(line(FILE, row, text)).unwrap();
    (project, store)
}

fn assert_location(store: &BookmarkStore, row: usize, state: AnchorState) {
    let bookmark = &store.bookmarks()[0];
    assert_eq!(
        (bookmark.target, bookmark.state),
        (Target::Line(row), state)
    );
}

#[test]
fn reconcile_keeps_a_line_whose_hash_still_matches() {
    let (project, mut store) = anchored("above\n  original\nbelow", 1);
    let stored_file = project.store_file();
    let mut snapshot = fs::read(&stored_file).unwrap();
    snapshot.push(b'\n');
    fs::write(&stored_file, &snapshot).unwrap();

    store
        .reconcile(Path::new(FILE), "above\r\n\toriginal   \r\nbelow")
        .unwrap();
    assert_location(&store, 1, AnchorState::Exact);
    assert_eq!(fs::read(stored_file).unwrap(), snapshot);
}

#[test]
fn reconcile_follows_a_line_moved_by_an_external_insert() {
    let (project, store) = anchored("above\noriginal\nbelow", 1);
    drop(store);
    let mut reopened = project.open();
    reopened
        .reconcile(Path::new(FILE), "inserted\nabove\noriginal\nbelow")
        .unwrap();
    assert_location(&reopened, 2, AnchorState::Exact);
    assert_location(&project.open(), 2, AnchorState::Exact);
}

#[test]
fn neighbours_disambiguate_duplicate_lines() {
    let (_project, mut store) = anchored("top\nabove\noriginal\nbelow\nend", 2);
    store
        .reconcile(
            Path::new(FILE),
            "above\noriginal\nother\noriginal\nunrelated\nabove\noriginal\nbelow",
        )
        .unwrap();
    assert_location(&store, 6, AnchorState::Exact);
}

#[test]
fn nearest_duplicate_wins_without_neighbour_context() {
    let before = "first\nsecond\nthird\noriginal\nlast";
    let (_project, mut store) = anchored(before, 3);
    store
        .reconcile(Path::new(FILE), "original\na\nb\nc\noriginal\nd")
        .unwrap();
    assert_location(&store, 4, AnchorState::Exact);

    let (_project, mut store) = anchored(before, 3);
    store
        .reconcile(Path::new(FILE), "a\nb\noriginal\nc\noriginal\nd")
        .unwrap();
    assert_location(&store, 2, AnchorState::Exact);
}

#[test]
fn line_beyond_200_lines_is_found_by_the_full_scan() {
    let (_project, mut store) = anchored("above\noriginal\nbelow", 1);
    let moved = format!("{}above\noriginal\nbelow", "padding\n".repeat(201));
    store.reconcile(Path::new(FILE), &moved).unwrap();
    assert_location(&store, 202, AnchorState::Exact);
}

#[test]
fn deleted_line_becomes_approximate_and_is_not_removed() {
    let (project, mut store) = anchored("above\noriginal\nbelow", 1);
    let id = store.bookmarks()[0].id;
    store.reconcile(Path::new(FILE), "above\nbelow").unwrap();
    assert_location(&store, 1, AnchorState::Approximate);
    assert_location(&project.open(), 1, AnchorState::Approximate);
    assert_eq!(project.open().bookmarks()[0].id, id);
}

#[test]
fn approximate_line_is_clamped_to_the_file_end() {
    let (_project, mut store) = anchored("above\nbetween\noriginal", 2);
    store.reconcile(Path::new(FILE), "above").unwrap();
    assert_location(&store, 0, AnchorState::Approximate);
    store.reconcile(Path::new(FILE), "").unwrap();
    assert_location(&store, 0, AnchorState::Approximate);
}

#[test]
fn sync_refreshes_the_anchor_and_restores_exact() {
    let (project, mut store) = anchored("above\noriginal\nbelow", 1);
    store
        .reconcile(Path::new(FILE), "above\nreplacement\nbelow")
        .unwrap();
    assert_location(&store, 1, AnchorState::Approximate);
    store
        .sync(Path::new(FILE), "above\nreplacement\nbelow")
        .unwrap();
    assert_location(&store, 1, AnchorState::Exact);

    let mut reopened = project.open();
    reopened
        .reconcile(Path::new(FILE), "inserted\nabove\nreplacement\nbelow")
        .unwrap();
    assert_location(&reopened, 2, AnchorState::Exact);
}

#[test]
fn store_file_contains_no_source_text() {
    let source = [
        "previous-source-sentinel",
        "bookmarked-source-sentinel",
        "following-source-sentinel",
    ];
    let (project, _store) = anchored(&source.join("\n"), 1);
    let bytes = fs::read_to_string(project.store_file()).unwrap();
    for text in source {
        assert!(!bytes.contains(text));
    }
}

#[test]
fn insert_above_a_closing_brace_bookmark_follows_the_original_brace() {
    let before = "function original() {\n  runOriginal();\n}\n// original tail";
    let (project, mut store) = anchored(before, 2);
    let after = format!("function added() {{\n  runAdded();\n}}\n{before}");
    store.reconcile(Path::new(FILE), &after).unwrap();
    assert_location(&store, 5, AnchorState::Exact);
    assert_location(&project.open(), 5, AnchorState::Exact);
}
