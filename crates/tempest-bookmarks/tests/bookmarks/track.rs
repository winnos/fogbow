use super::{Project, file, line};
use std::{fs, ops::Range, path::Path};
use tempest_bookmarks::{AnchorState, BookmarkStore, Target};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

const SOURCE: &str = "before\ntarget\nafter";
const FILE: &str = "main.ts";

fn apply(store: &mut BookmarkStore, text: &str, changes: Vec<Change>) -> Buffer {
    let mut buffer = Buffer::new(text);
    let mut carets = SelectionSet::default();
    let transaction = Transaction::new(changes, carets.clone(), carets.clone());
    let record = transaction.apply(&mut buffer, &mut carets).unwrap();
    store.apply_edits(Path::new(FILE), &record.edits);
    buffer
}

fn assert_track(
    text: &str,
    row: usize,
    range: Range<usize>,
    replacement: &str,
    target: usize,
    state: AnchorState,
) {
    let project = Project::new();
    let mut store = project.open();
    let id = store.add(line(FILE, row, text)).unwrap();
    apply(&mut store, text, vec![Change::new(range, replacement)]);
    let bookmark = &store.bookmarks()[0];
    assert_eq!(
        (bookmark.id, bookmark.target, bookmark.state),
        (id, Target::Line(target), state)
    );
}

#[test]
fn insert_above_shifts_the_bookmark_down() {
    assert_track(SOURCE, 1, 0..0, "new\n", 2, AnchorState::Exact);
}

#[test]
fn delete_above_shifts_it_up() {
    assert_track(
        "top\nbefore\ntarget\nafter",
        2,
        0..4,
        "",
        1,
        AnchorState::Exact,
    );
}

#[test]
fn edit_below_leaves_it_alone() {
    assert_track(SOURCE, 1, 14..14, "new\n", 1, AnchorState::Exact);
}

#[test]
fn typing_on_the_bookmarked_line_keeps_it() {
    assert_track(SOURCE, 1, 9..9, "typing", 1, AnchorState::Exact);
}

#[test]
fn newline_at_column_zero_pushes_the_line_down() {
    assert_track(SOURCE, 1, 7..7, "\n", 2, AnchorState::Exact);
}

#[test]
fn splitting_the_line_keeps_the_first_half() {
    assert_track(SOURCE, 1, 9..9, "\n", 1, AnchorState::Exact);
    assert_track(SOURCE, 1, 7..7, "\nprefix", 1, AnchorState::Exact);
    assert_track(SOURCE, 1, 9..16, "", 1, AnchorState::Exact);
}

#[test]
fn deleting_the_line_marks_it_approximate_at_the_deletion_start() {
    assert_track(SOURCE, 1, 7..14, "", 1, AnchorState::Approximate);
    assert_track(
        SOURCE,
        1,
        2..14,
        "replacement\nnew\n",
        0,
        AnchorState::Approximate,
    );
}

#[test]
fn replacing_the_line_content_keeps_it_exact() {
    assert_track(
        SOURCE,
        1,
        7..13,
        "replacement\ncontinued",
        1,
        AnchorState::Exact,
    );
}

#[test]
fn joining_with_the_line_above_moves_to_the_joined_line() {
    assert_track(SOURCE, 1, 6..7, "", 0, AnchorState::Exact);
    assert_track(SOURCE, 1, 6..9, "\nreplacement\n", 2, AnchorState::Exact);
}

#[test]
fn apply_edits_does_not_write_the_store() {
    let project = Project::new();
    let mut store = project.open();
    let id = store.add(line(FILE, 1, SOURCE)).unwrap();
    let snapshot = project.store_file();
    let original = fs::read(&snapshot).unwrap();
    let buffer = apply(
        &mut store,
        SOURCE,
        vec![Change::new(0..0, "new\n"), Change::new(7..7, "\n")],
    );
    assert_eq!(store.bookmarks()[0].target, Target::Line(3));
    assert_eq!(fs::read(&snapshot).unwrap(), original);

    store.set_description(id, "renamed before sync").unwrap();
    assert_eq!(project.open().bookmarks()[0].target, Target::Line(1));
    store.sync(Path::new(FILE), &buffer.to_string()).unwrap();
    assert_eq!(project.open().bookmarks()[0].target, Target::Line(3));
}

#[test]
fn file_bookmark_ignores_edits() {
    let project = Project::new();
    let mut store = project.open();
    store.add(file(FILE)).unwrap();
    let original = store.bookmarks()[0].clone();
    apply(
        &mut store,
        SOURCE,
        vec![Change::new(0..SOURCE.len(), "changed")],
    );
    assert_eq!(store.bookmarks(), [original]);
}

#[test]
fn sync_saved_keeps_newer_live_edits_and_persists_the_written_text() {
    let project = Project::new();
    let mut store = project.open();
    let id = store.add(line(FILE, 1, SOURCE)).unwrap();
    let saved = apply(
        &mut store,
        SOURCE,
        vec![Change::new(0..0, "saved\n"), Change::new(7..13, "updated")],
    )
    .to_string();
    apply(&mut store, &saved, vec![Change::new(0..0, "unsaved\n")]);
    store
        .sync_saved(Path::new(FILE), &saved, &[(id, 2)])
        .unwrap();
    assert_eq!(store.bookmarks()[0].target, Target::Line(3));
    let mut reopened = project.open();
    assert_eq!(reopened.bookmarks()[0].target, Target::Line(2));
    reopened
        .reconcile(Path::new(FILE), &format!("external\n{saved}"))
        .unwrap();
    assert_eq!(
        (
            reopened.bookmarks()[0].target,
            reopened.bookmarks()[0].state
        ),
        (Target::Line(3), AnchorState::Exact)
    );
}

#[test]
fn backward_line_deletion_marks_the_bookmark_approximate() {
    assert_track("a\nb", 1, 1..3, "", 0, AnchorState::Approximate);
    assert_track("a\nbc", 1, 1..3, "", 0, AnchorState::Exact);

    let project = Project::new();
    project.open().add(line(FILE, 1, "a\nb")).unwrap();
    let mut reopened = project.open();
    apply(&mut reopened, "a\nb", vec![Change::new(1..3, "")]);
    assert_eq!(reopened.bookmarks()[0].state, AnchorState::Approximate);

    let project = Project::new();
    let mut store = project.open();
    store.add(line(FILE, 1, "a\nb")).unwrap();
    let buffer = apply(&mut store, "a\nb", vec![Change::new(3..3, "c")]);
    let buffer = apply(&mut store, &buffer.to_string(), vec![Change::new(1..4, "")]);
    assert_eq!(store.bookmarks()[0].state, AnchorState::Approximate);

    store.sync(Path::new(FILE), &buffer.to_string()).unwrap();
    assert_eq!(project.open().bookmarks()[0].state, AnchorState::Exact);
}

#[test]
fn backward_deletion_recognizes_the_entire_line_after_a_join() {
    let project = Project::new();
    let mut store = project.open();
    store.add(line(FILE, 1, "a\nbc\nde")).unwrap();
    let joined = apply(&mut store, "a\nbc\nde", vec![Change::new(3..5, "")]);
    assert_eq!(joined.to_string(), "a\nbde");
    apply(&mut store, &joined.to_string(), vec![Change::new(1..5, "")]);
    assert_eq!(store.bookmarks()[0].state, AnchorState::Approximate);
}
