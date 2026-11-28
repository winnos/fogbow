use std::{
    fs,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use tempest_project::{ChangeKind, ProjectEvent, ProjectWatcher};

const NATIVE_DEADLINE: Duration = Duration::from_secs(30);

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn native_watcher_reports_a_file_created_after_registration() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (send, events) = mpsc::channel();
    let _watcher = ProjectWatcher::new(root, move |result| {
        let _ = send.send(result);
    })
    .unwrap();
    let setup = events.recv_timeout(NATIVE_DEADLINE).unwrap().unwrap();
    assert!(matches!(setup, ProjectEvent::Changes(changes) if changes.is_empty()));

    fs::write(root.join("main.ts"), "export {};").unwrap();
    let deadline = Instant::now() + NATIVE_DEADLINE;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("native watcher did not report main.ts within 30 s");
        let event = events
            .recv_timeout(remaining)
            .expect("native watcher did not report main.ts within 30 s")
            .unwrap();
        if matches!(event, ProjectEvent::Changes(changes) if changes.iter().any(|change|
            change.path == Path::new("main.ts") && change.kind == ChangeKind::Changed))
        {
            break;
        }
    }
}
