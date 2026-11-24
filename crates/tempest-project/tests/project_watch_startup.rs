use std::{
    fs,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};
use tempest_project::{ProjectEvent, ProjectWatcher};

/// A file written just before the watcher starts is existing state, not a change.
/// Several watchers start at once because the native backend reports pre-start
/// writes most often under load.
#[test]
#[ignore = "PRODUCT BUG: writes made just before ProjectWatcher::new can be reported as changes after the setup batch"]
fn write_just_before_start_is_not_reported_after_setup() {
    let workers: Vec<_> = (0..12)
        .map(|_| {
            thread::spawn(|| {
                let directory = tempfile::tempdir().unwrap();
                let root = directory.path().canonicalize().unwrap();
                fs::write(root.join("before.ts"), "written before start").unwrap();
                let (send, events) = mpsc::channel();
                let _watcher = ProjectWatcher::new(&root, move |result| {
                    let _ = send.send(result);
                })
                .unwrap();
                let setup = events
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert!(matches!(setup, ProjectEvent::Changes(changes) if changes.is_empty()));
                match events.recv_timeout(Duration::from_millis(800)) {
                    Err(RecvTimeoutError::Timeout) => None,
                    other => Some(format!("{other:?}")),
                }
            })
        })
        .collect();
    let reported: Vec<_> = workers
        .into_iter()
        .filter_map(|worker| worker.join().unwrap())
        .collect();
    assert!(
        reported.is_empty(),
        "pre-start writes reported: {reported:#?}"
    );
}
