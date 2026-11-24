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
            .recv_timeout(Duration::from_secs(5))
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
