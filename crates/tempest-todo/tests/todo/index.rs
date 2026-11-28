use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent, ProjectWatcher};
use tempest_todo::{Pattern, Patterns, TodoIndex};

fn write(root: &Path, relative: &str, contents: impl AsRef<[u8]>) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, contents).unwrap();
    path
}

fn scan(root: &Path) -> TodoIndex {
    TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap()
}

fn event(path: &str, kind: ChangeKind) -> ProjectEvent {
    ProjectEvent::Changes(vec![ProjectChange {
        path: path.into(),
        kind,
    }])
}

fn texts(index: &TodoIndex) -> Vec<&str> {
    index
        .items()
        .into_iter()
        .map(|item| item.text.as_str())
        .collect()
}

#[test]
fn scan_skips_node_modules_and_gitignored_files() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, ".gitignore", "ignored.ts\n");
    for relative in [
        "ignored.ts",
        "node_modules/pkg/a.ts",
        "src/node_modules/a.ts",
        ".git/a.ts",
    ] {
        write(root, relative, "// TODO: skipped");
    }
    write(root, "src/main.ts", "// TODO: included");
    assert_eq!(texts(&scan(root)), ["TODO: included"]);
}

#[test]
fn scan_skips_binary_and_oversized_files() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "binary.ts", b"// TODO: binary\0\n");
    write(root, "invalid.ts", b"// TODO: invalid UTF-8\xff\n");
    let mut contents = b"// TODO: at the limit\n".to_vec();
    contents.resize(1024 * 1024, b' ');
    write(root, "limit.ts", &contents);
    contents.push(b' ');
    write(root, "oversized.ts", &contents);
    assert_eq!(texts(&scan(root)), ["TODO: at the limit"]);
}

#[test]
fn items_group_by_file_in_path_order() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "z.ts", "// TODO: last");
    write(root, "a.ts", "// FIXME: first\n// TODO: second");
    write(root, "empty.ts", "// no marker");
    let index = scan(root);
    let groups = index.by_file();
    let names: Vec<_> = groups.iter().map(|(path, _)| *path).collect();
    assert_eq!(names, [Path::new("a.ts"), Path::new("z.ts")]);
    let lines: Vec<_> = groups[0].1.iter().map(|item| item.line).collect();
    assert_eq!(lines, [0, 1]);
    assert_eq!(
        texts(&index),
        ["FIXME: first", "TODO: second", "TODO: last"]
    );
}

#[test]
fn items_group_by_pattern_in_pattern_order() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(
        root,
        "a.ts",
        "// ASK: custom last\n// FIXME: second\n// TODO: first",
    );
    write(root, "b.ts", "// REVIEW: custom first\n// TODO: another");
    let patterns = Patterns::new(&[
        Pattern {
            name: "Review".into(),
            regex: "REVIEW".into(),
            case_sensitive: true,
        },
        Pattern {
            name: "Ask".into(),
            regex: "ASK".into(),
            case_sensitive: true,
        },
    ])
    .unwrap();
    let index = TodoIndex::scan(root, patterns).unwrap();
    let groups = index.by_pattern();
    let names: Vec<_> = groups.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["TODO", "FIXME", "Review", "Ask"]);
    let todo: Vec<_> = groups[0].1.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(todo, ["TODO: first", "TODO: another"]);
}

#[test]
fn modified_file_is_rescanned_and_others_are_not_read() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "changed.ts", "// TODO: old");
    let other = write(root, "other.ts", "// TODO: original");
    let mut index = scan(root);
    write(root, "changed.ts", "// FIXME: now");
    // A privileged test runner could still open mode 000, so change the contents as well.
    write(root, "other.ts", "// TODO: would be seen if reread");
    fs::set_permissions(other, fs::Permissions::from_mode(0o000)).unwrap();
    index
        .apply(&event("changed.ts", ChangeKind::Changed))
        .unwrap();
    assert_eq!(texts(&index), ["FIXME: now", "TODO: original"]);
}

#[test]
fn removed_file_drops_its_items() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let path = write(root, "removed.ts", "// TODO: this goes away");
    write(root, "kept.ts", "// FIXME: keep");
    let mut index = scan(root);
    assert_eq!(index.items().len(), 2);
    fs::remove_file(path).unwrap();
    // A replacement can arrive on disk before this removal batch is applied.
    write(root, "removed.ts", "// TODO: replacement");
    index
        .apply(&event("removed.ts", ChangeKind::Removed))
        .unwrap();
    assert_eq!(texts(&index), ["FIXME: keep"]);
}

#[test]
fn created_file_adds_its_items() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let mut index = scan(root);
    write(root, "new.ts", "// TODO: added");
    index.apply(&event("new.ts", ChangeKind::Changed)).unwrap();
    assert_eq!(texts(&index), ["TODO: added"]);
}

#[test]
fn rescan_event_rebuilds_the_index() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "a.ts", "// TODO: was visible");
    write(root, "b.ts", "// TODO: also visible");
    let mut index = scan(root);
    assert_eq!(index.items().len(), 2);
    write(root, ".gitignore", "a.ts\n");
    write(root, "b.ts", "// TODO: changed");
    write(root, "c.ts", "// FIXME: new");
    index.apply(&ProjectEvent::Rescan).unwrap();
    assert_eq!(texts(&index), ["TODO: changed", "FIXME: new"]);
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn index_follows_a_real_project_watcher() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "tracked.ts", "// TODO: before");
    let mut index = scan(root);
    assert_eq!(texts(&index), ["TODO: before"]);

    let (send, events) = mpsc::channel();
    let _watcher = ProjectWatcher::new(root, move |result| {
        let _ = send.send(result);
    })
    .unwrap();
    let receive = || {
        events
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .unwrap()
    };
    assert!(matches!(receive(), ProjectEvent::Changes(changes) if changes.is_empty()));

    write(root, "tracked.ts", "// FIXME: after");
    let update = receive();
    assert!(
        matches!(&update, ProjectEvent::Changes(changes) if changes.as_slice() == [
            ProjectChange { path: "tracked.ts".into(), kind: ChangeKind::Changed },
        ])
    );
    index.apply(&update).unwrap();
    assert_eq!(texts(&index), ["FIXME: after"]);
}
