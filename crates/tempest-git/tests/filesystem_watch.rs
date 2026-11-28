use std::{
    fs,
    sync::mpsc,
    time::{Duration, Instant},
};

use tempest_git::{GitWatcher, discover, fixture::git};

const TIMEOUT: Duration = Duration::from_secs(30);

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn writing_head_publishes_a_native_head_change() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]).unwrap();
    git(root, &["commit", "--allow-empty", "-m", "initial"]).unwrap();
    git(root, &["branch", "topic"]).unwrap();
    let git_dir = discover(root).unwrap().git_dir;
    let (send, receive) = mpsc::channel();
    let _watcher = GitWatcher::new(&git_dir, move |change| {
        let _ = send.send(change);
    })
    .unwrap();

    // Write an existing watched file directly, avoiding a nested ref creation or lockfile rename.
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
    // A delayed replay of the fixture commit can include other flags.
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let change = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("native Git HEAD change");
        if change.head {
            break;
        }
    }
}
