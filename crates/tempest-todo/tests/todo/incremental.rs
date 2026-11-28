use std::{fs, path::Path, sync::mpsc, time::Duration};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent, ProjectWatcher};
use tempest_todo::{Patterns, TodoIndex};

fn changed(path: &str) -> ProjectEvent {
    ProjectEvent::Changes(vec![ProjectChange {
        path: path.into(),
        kind: ChangeKind::Changed,
    }])
}

fn files(index: &TodoIndex) -> Vec<&Path> {
    index.by_file().into_iter().map(|(path, _)| path).collect()
}

#[test]
fn editing_away_the_last_todo_drops_the_file_group() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("a.ts"), "// TODO: remove me").unwrap();
    fs::write(root.join("b.ts"), "// FIXME: stays").unwrap();
    let mut index = TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap();
    assert_eq!(files(&index), [Path::new("a.ts"), Path::new("b.ts")]);

    fs::write(root.join("a.ts"), "// done").unwrap();
    index.apply(&changed("a.ts")).unwrap();
    assert_eq!(files(&index), [Path::new("b.ts")]);
    let groups = index.by_pattern();
    let names: Vec<_> = groups.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["FIXME"]);
}

#[test]
fn applying_the_same_change_twice_does_not_duplicate_items() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let mut index = TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap();
    fs::write(root.join("a.ts"), "// TODO: one\n// FIXME: two").unwrap();
    index.apply(&changed("a.ts")).unwrap();
    index.apply(&changed("a.ts")).unwrap();
    assert_eq!(index.items().len(), 2);
}

#[test]
fn changed_file_of_an_unsupported_type_adds_nothing() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let mut index = TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap();
    fs::write(root.join("notes.txt"), "// TODO: not source").unwrap();
    fs::write(root.join("data.json"), "// TODO: plain json").unwrap();
    index.apply(&changed("notes.txt")).unwrap();
    index.apply(&changed("data.json")).unwrap();
    assert!(index.items().is_empty());
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn native_directory_move_reconciles_todo_paths() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().join("project");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.ts"), "// TODO: moved").unwrap();
    let mut index = TodoIndex::scan(&root, Patterns::new(&[]).unwrap()).unwrap();
    assert_eq!(files(&index), [Path::new("src/a.ts")]);

    let (send, events) = mpsc::channel();
    let _watcher = ProjectWatcher::new(&root, move |event| {
        let _ = send.send(event);
    })
    .unwrap();
    let receive = || {
        events
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .unwrap()
    };
    assert!(matches!(receive(), ProjectEvent::Changes(paths) if paths.is_empty()));

    fs::rename(root.join("src"), root.join("lib")).unwrap();
    index.apply(&receive()).unwrap();
    assert_eq!(files(&index), [Path::new("lib/a.ts")]);

    fs::rename(root.join("lib"), project.path().join("outside")).unwrap();
    while !index.items().is_empty() {
        index.apply(&receive()).unwrap();
    }
}

#[test]
fn directory_move_events_reconcile_todo_paths() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().join("project");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.ts"), "// TODO: moved").unwrap();
    let mut index = TodoIndex::scan(&root, Patterns::new(&[]).unwrap()).unwrap();
    assert_eq!(files(&index), [Path::new("src/a.ts")]);

    fs::rename(root.join("src"), root.join("lib")).unwrap();
    index.apply(&ProjectEvent::Rescan).unwrap();
    index
        .apply(&ProjectEvent::Changes(vec![
            ProjectChange {
                path: "src".into(),
                kind: ChangeKind::Removed,
            },
            ProjectChange {
                path: "lib/a.ts".into(),
                kind: ChangeKind::Changed,
            },
        ]))
        .unwrap();
    assert_eq!(files(&index), [Path::new("lib/a.ts")]);

    fs::rename(root.join("lib"), project.path().join("outside")).unwrap();
    index.apply(&ProjectEvent::Rescan).unwrap();
    index
        .apply(&ProjectEvent::Changes(vec![ProjectChange {
            path: "lib".into(),
            kind: ChangeKind::Removed,
        }]))
        .unwrap();
    assert!(files(&index).is_empty());
}

#[cfg(unix)]
fn assert_unreadable_file_is_reported(index: &TodoIndex) {
    let errors: Vec<_> = index
        .unreadable_files()
        .map(|(path, error)| (path, error.kind()))
        .collect();
    assert_eq!(
        errors,
        [(Path::new("b.ts"), std::io::ErrorKind::PermissionDenied)]
    );
}

#[cfg(unix)]
#[test]
fn unreadable_file_does_not_discard_the_rest_of_the_scan() {
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let unreadable = root.join("b.ts");
    fs::write(&unreadable, "// TODO: inaccessible").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&unreadable).is_ok() {
        return; // Privileged users can read mode-000 files.
    }
    fs::write(root.join("a.ts"), "// TODO: keep").unwrap();

    let index = TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap();
    assert_eq!(files(&index), [Path::new("a.ts")]);
    assert_unreadable_file_is_reported(&index);
}

#[cfg(unix)]
#[test]
fn unreadable_file_does_not_discard_other_changes_in_the_batch() {
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let readable = root.join("a.ts");
    let unreadable = root.join("b.ts");
    fs::write(&readable, "// TODO: original").unwrap();
    fs::write(&unreadable, "// TODO: before permissions change").unwrap();
    let mut index = TodoIndex::scan(root, Patterns::new(&[]).unwrap()).unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&unreadable).is_ok() {
        return; // Privileged users can read mode-000 files.
    }
    fs::write(&readable, "// TODO: updated").unwrap();

    let update = ProjectEvent::Changes(
        ["a.ts", "b.ts"]
            .into_iter()
            .map(|path| ProjectChange {
                kind: ChangeKind::Changed,
                path: path.into(),
            })
            .collect(),
    );
    index.apply(&update).unwrap();
    assert_eq!(files(&index), [Path::new("a.ts")]);
    assert_eq!(index.items()[0].text, "TODO: updated");
    assert_unreadable_file_is_reported(&index);

    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600)).unwrap();
    index.apply(&changed("b.ts")).unwrap();
    assert_eq!(files(&index), [Path::new("a.ts"), Path::new("b.ts")]);
    assert!(index.unreadable_files().next().is_none());
}
