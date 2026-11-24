use std::{
    fs,
    io::Write,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent, ProjectWatcher, WatchError};

type Events = Receiver<Result<ProjectEvent, WatchError>>;

fn start(root: &Path) -> (ProjectWatcher, Events) {
    let (send, events) = mpsc::channel();
    let watcher = ProjectWatcher::new(root, move |result| {
        let _ = send.send(result);
    })
    .unwrap();
    (watcher, events)
}

fn receive(events: &Events) -> ProjectEvent {
    events
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap()
}

fn watched(root: &Path) -> (ProjectWatcher, Events) {
    let (watcher, events) = start(root);
    assert!(matches!(receive(&events), ProjectEvent::Changes(paths) if paths.is_empty()));
    (watcher, events)
}

fn one_change(events: &Events, relative: &str, kind: ChangeKind) {
    let ProjectEvent::Changes(changes) = receive(events) else {
        panic!("expected a change batch for {relative}");
    };
    assert_eq!(
        changes,
        [ProjectChange {
            path: relative.into(),
            kind,
        }]
    );
}

fn assert_quiet(events: &Events) {
    let extra = events.recv_timeout(Duration::from_millis(600));
    assert!(matches!(extra, Err(RecvTimeoutError::Timeout)), "{extra:?}");
}

#[test]
fn initial_empty_batch_acknowledges_setup() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("existing.ts"), "sample").unwrap();
    let (_watcher, events) = start(root);
    assert!(matches!(receive(&events), ProjectEvent::Changes(paths) if paths.is_empty()));
    assert_quiet(&events);
}

#[test]
fn creating_a_file_reports_changed_with_a_relative_path() {
    let directory = tempfile::tempdir().unwrap();
    let (_watcher, events) = watched(directory.path());
    fs::write(directory.path().join("main.ts"), "export {};").unwrap();
    one_change(&events, "main.ts", ChangeKind::Changed);
}

#[test]
fn modifying_reports_changed_and_removing_reports_removed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing.ts");
    fs::write(&path, "old").unwrap();
    let (_watcher, events) = watched(directory.path());
    fs::write(&path, "new contents").unwrap();
    one_change(&events, "existing.ts", ChangeKind::Changed);
    fs::remove_file(path).unwrap();
    one_change(&events, "existing.ts", ChangeKind::Removed);
}

#[test]
fn file_created_and_deleted_across_windows_is_reported_removed() {
    let directory = tempfile::tempdir().unwrap();
    let (_watcher, events) = watched(directory.path());
    let path = directory.path().join("transient.ts");
    fs::write(&path, "temporary").unwrap();
    one_change(&events, "transient.ts", ChangeKind::Changed);
    fs::remove_file(path).unwrap();
    one_change(&events, "transient.ts", ChangeKind::Removed);
    assert_quiet(&events);
}

#[test]
fn rapid_writes_to_one_file_collapse_into_one_entry() {
    let directory = tempfile::tempdir().unwrap();
    let (_watcher, events) = watched(directory.path());
    let mut file = fs::File::create(directory.path().join("burst.ts")).unwrap();
    for index in 0..20 {
        writeln!(file, "{index}").unwrap();
    }
    drop(file);
    one_change(&events, "burst.ts", ChangeKind::Changed);
    assert_quiet(&events);
}

#[test]
fn changes_are_delivered_within_a_bound_while_events_keep_arriving() {
    struct Writer {
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Drop for Writer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (_watcher, events) = watched(root);
    fs::write(root.join("a.txt"), "initial change").unwrap();
    let start = Instant::now();

    let stop = Arc::new(AtomicBool::new(false));
    let writer_stop = Arc::clone(&stop);
    let path = root.join("b.txt");
    let handle = thread::spawn(move || {
        while !writer_stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(6) {
            let _ = fs::write(&path, b"ongoing change");
            thread::sleep(Duration::from_millis(50));
        }
    });
    let _writer = Writer {
        stop,
        handle: Some(handle),
    };

    let bound = Duration::from_secs(3);
    let mut delivered = false;
    while let Some(remaining) = bound.checked_sub(start.elapsed()) {
        let Ok(event) = events.recv_timeout(remaining) else {
            break;
        };
        if matches!(event.unwrap(), ProjectEvent::Changes(changes)
            if changes.iter().any(|change| change.path == Path::new("a.txt")))
        {
            delivered = true;
            break;
        }
    }
    assert!(delivered, "a.txt was not reported within 3 s");
}

#[test]
fn changes_under_node_modules_and_git_are_not_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for parent in [".git", "node_modules", "src/.git", "src/node_modules"] {
        fs::create_dir_all(root.join(parent)).unwrap();
    }
    let (_watcher, events) = watched(root);
    for parent in [".git", "node_modules", "src/.git", "src/node_modules"] {
        fs::write(root.join(parent).join("excluded.ts"), "excluded").unwrap();
    }
    assert_quiet(&events);
    fs::write(root.join("included.ts"), "included").unwrap();
    one_change(&events, "included.ts", ChangeKind::Changed);
}

#[test]
fn gitignored_file_is_not_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
    let (_watcher, events) = watched(root);
    fs::write(root.join("ignored.tmp"), "ignored").unwrap();
    assert_quiet(&events);
    fs::write(root.join("included.ts"), "included").unwrap();
    one_change(&events, "included.ts", ChangeKind::Changed);
}

#[test]
fn editing_gitignore_emits_rescan_and_applies_the_new_rules() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let ignore = root.join(".gitignore");
    fs::write(&ignore, ".gitignore\nold.ts\n").unwrap();
    let (_watcher, events) = watched(root);
    fs::write(&ignore, ".gitignore\nnew.ts\n").unwrap();
    assert!(matches!(receive(&events), ProjectEvent::Rescan));
    fs::write(root.join("new.ts"), "newly ignored").unwrap();
    assert_quiet(&events);
    fs::write(root.join("old.ts"), "now visible").unwrap();
    one_change(&events, "old.ts", ChangeKind::Changed);
}

#[test]
fn symlinked_file_is_not_reported() {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let root = directory.path();
    let target = external.path().join("source.ts");
    fs::write(&target, "outside project").unwrap();

    let (_watcher, events) = watched(root);
    let file_link = root.join("file-link.ts");
    let dir_link = root.join("dir-link");
    std::os::unix::fs::symlink(&target, &file_link).unwrap();
    std::os::unix::fs::symlink(external.path(), &dir_link).unwrap();
    fs::write(file_link, "linked file").unwrap();
    fs::write(dir_link.join("new.ts"), "linked directory").unwrap();
    assert_quiet(&events);
    fs::write(root.join("included.ts"), "included").unwrap();
    one_change(&events, "included.ts", ChangeKind::Changed);
}

#[test]
fn nested_directory_changes_are_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("src/deep")).unwrap();
    let (_watcher, events) = watched(root);
    fs::write(root.join("src/deep/file.ts"), "nested").unwrap();
    one_change(&events, "src/deep/file.ts", ChangeKind::Changed);
}

#[test]
fn dropping_the_watcher_stops_callbacks() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (watcher, events) = watched(root);
    fs::write(root.join("before-drop.ts"), "before drop").unwrap();
    drop(watcher);
    fs::write(root.join("after-drop.ts"), "after drop").unwrap();

    let mut in_flight = 0;
    loop {
        match events.recv_timeout(Duration::from_millis(600)) {
            Ok(Ok(ProjectEvent::Changes(changes))) => {
                in_flight += 1;
                assert!(in_flight <= 1, "more than one callback after drop");
                assert_eq!(
                    changes,
                    [ProjectChange {
                        path: "before-drop.ts".into(),
                        kind: ChangeKind::Changed,
                    }]
                );
            }
            Ok(event) => panic!("unexpected callback after drop: {event:?}"),
            Err(RecvTimeoutError::Disconnected | RecvTimeoutError::Timeout) => break,
        }
    }
}

#[test]
fn a_continuous_stream_is_delivered_in_repeated_coalesced_batches() {
    struct Writer {
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Drop for Writer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (_watcher, events) = watched(root);
    let start = Instant::now();

    let stop = Arc::new(AtomicBool::new(false));
    let writer_stop = Arc::clone(&stop);
    let path = root.join("b.txt");
    let handle = thread::spawn(move || {
        while !writer_stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(6) {
            let _ = fs::write(&path, b"ongoing change");
            thread::sleep(Duration::from_millis(50));
        }
    });
    let _writer = Writer {
        stop,
        handle: Some(handle),
    };

    let window = Duration::from_millis(3500);
    let mut deliveries = 0;
    while let Some(remaining) = window.checked_sub(start.elapsed()) {
        let Ok(event) = events.recv_timeout(remaining) else {
            break;
        };
        if matches!(event.unwrap(), ProjectEvent::Changes(changes)
            if changes.iter().any(|change| change.path == Path::new("b.txt")))
        {
            deliveries += 1;
        }
    }
    assert!(
        (2..=8).contains(&deliveries),
        "expected 2 to 8 batches for b.txt in 3.5 s, got {deliveries}"
    );
}
