use std::{
    fs,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use tempest_git::{GitChange, GitWatcher, discover, fixture::git};

const TIMEOUT: Duration = Duration::from_secs(30);

fn watch(git_dir: PathBuf, deadline: Instant) -> (GitWatcher, mpsc::Receiver<GitChange>) {
    let (send, receive) = mpsc::channel();
    let (ready, setup) = mpsc::channel();
    thread::spawn(move || {
        let watcher = GitWatcher::new(&git_dir, move |change| {
            let _ = send.send(change);
        });
        let _ = ready.send(watcher);
    });
    let watcher = setup
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("native Git watcher registration")
        .unwrap();
    (watcher, receive)
}

fn wait_for_change(events: mpsc::Receiver<GitChange>, expected: GitChange, deadline: Instant) {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "expected native Git change {expected:?}"
        );
        let change = events
            .recv_timeout(remaining)
            .unwrap_or_else(|error| panic!("expected native Git change {expected:?}: {error}"));
        let rescan = change.head && change.index && change.refs && change.sequence;
        if !rescan
            && (!expected.head || change.head)
            && (!expected.index || change.index)
            && (!expected.refs || change.refs)
            && (!expected.sequence || change.sequence)
        {
            return;
        }
    }
}

#[test]
#[ignore = "waits for real FSEvents delivery, which has no latency bound on a loaded host; run scripts/test-native-watch.sh"]
fn writing_head_publishes_a_native_head_change() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]).unwrap();
    git(root, &["commit", "--allow-empty", "-m", "initial"]).unwrap();
    git(root, &["branch", "topic"]).unwrap();
    git(root, &["commit", "--allow-empty", "-m", "advance main"]).unwrap();
    let git_dir = discover(root).unwrap().git_dir;
    let deadline = Instant::now() + TIMEOUT;
    let (_watcher, events) = watch(git_dir.clone(), deadline);

    // Write an existing watched file directly, avoiding a nested ref creation or lockfile rename.
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
    // Require a HEAD change distinguishable from a rescan, which sets every flag.
    wait_for_change(
        events,
        GitChange {
            head: true,
            ..GitChange::default()
        },
        deadline,
    );
}

#[test]
#[ignore = "waits for real FSEvents delivery; run scripts/test-native-watch.sh"]
fn linked_worktree_reports_native_change_to_its_shared_ref() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("main");
    let linked = fixture.path().join("linked");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-b", "main"]).unwrap();
    git(&root, &["commit", "--allow-empty", "-m", "initial"]).unwrap();
    git(
        &root,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    )
    .unwrap();
    git(&root, &["commit", "--allow-empty", "-m", "advance main"]).unwrap();
    let tip = git(&root, &["rev-parse", "HEAD"]).unwrap();
    let git_dir = discover(&linked).unwrap().git_dir;
    assert_ne!(git_dir, discover(&root).unwrap().git_dir);

    let deadline = Instant::now() + TIMEOUT;
    let (_watcher, events) = watch(git_dir, deadline);
    git(&root, &["update-ref", "refs/heads/linked", &tip]).unwrap();
    wait_for_change(
        events,
        GitChange {
            head: true,
            refs: true,
            ..GitChange::default()
        },
        deadline,
    );
}
