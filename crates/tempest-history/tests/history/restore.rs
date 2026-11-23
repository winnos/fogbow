use crate::support::Sandbox;
use std::fs;
use tempest_diff::{Hunk, Line, LineKind};
use tempest_history::{HistoryError, Retention, Side};

#[test]
fn restore_snapshots_the_current_bytes_and_can_be_undone() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let old = store.record(&path, b"old\n").unwrap().unwrap();
    fs::write(&path, b"current\r\n").unwrap();

    store.restore(&path, old.id).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"old\n");
    let revisions = store.revisions(&path).unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[1], old);
    let undo = revisions[0];
    assert_eq!(store.content(&path, undo.id).unwrap(), b"current\r\n");

    store.restore(&path, undo.id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"current\r\n");
}

#[test]
fn restores_a_deleted_file_without_adding_an_undo_revision() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    fs::write(&path, b"saved\n").unwrap();
    let saved = store.record(&path, b"saved\n").unwrap().unwrap();
    fs::remove_file(&path).unwrap();

    store.restore(&path, saved.id).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"saved\n");
    assert_eq!(store.revisions(&path).unwrap(), [saved]);
}

#[test]
fn unknown_restore_revision_leaves_the_file_and_index_untouched() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let revision = store.record(&path, b"saved").unwrap().unwrap();
    fs::write(&path, b"current").unwrap();

    assert!(matches!(
        store.restore(&path, u64::MAX),
        Err(HistoryError::NoSuchRevision)
    ));
    assert_eq!(fs::read(&path).unwrap(), b"current");
    assert_eq!(store.revisions(&path).unwrap(), [revision]);
}

#[test]
fn restore_preserves_an_oversized_current_file() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let revision = store.record(&path, b"saved").unwrap().unwrap();
    let current = vec![b'x'; 8 * 1024 * 1024 + 1];
    fs::write(&path, &current).unwrap();

    let result = store.restore(&path, revision.id);
    assert!(matches!(result, Err(HistoryError::TooLarge)), "{result:?}");
    assert!(fs::read(&path).unwrap() == current);
    assert_eq!(store.revisions(&path).unwrap(), [revision]);
}

#[test]
fn diffs_revisions_and_caller_content_with_exact_line_bytes() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let old = store.record(&path, b"old\r\n").unwrap().unwrap();
    let new = store.record(&path, b"new\xff").unwrap().unwrap();
    let expected = [Hunk {
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        section: Vec::new(),
        lines: vec![
            Line {
                kind: LineKind::Removed,
                content: b"old\r\n".to_vec(),
                no_newline: false,
            },
            Line {
                kind: LineKind::Added,
                content: b"new\xff".to_vec(),
                no_newline: true,
            },
        ],
    }];
    for sides in [
        (Side::Revision(old.id), Side::Revision(new.id)),
        (Side::Revision(old.id), Side::Content(b"new\xff")),
        (Side::Content(b"old\r\n"), Side::Revision(new.id)),
    ] {
        assert_eq!(store.diff(&path, sides.0, sides.1).unwrap(), expected);
    }
    assert!(
        store
            .diff(&path, Side::Revision(old.id), Side::Content(b"old\r\n"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn diff_rejects_nul_on_either_side() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let binary = store.record(&path, b"a\0b").unwrap().unwrap();
    let revision = Side::Revision(binary.id);
    let text = Side::Content(b"abc");

    assert!(matches!(
        store.diff(&path, revision, text),
        Err(HistoryError::Binary)
    ));
    assert!(matches!(
        store.diff(&path, Side::Content(b"abc"), Side::Content(b"\0")),
        Err(HistoryError::Binary)
    ));
}
