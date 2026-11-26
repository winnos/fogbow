use std::{
    fs,
    path::Path,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

use tempest_git::{GitChange, GitWatcher, discover};

use crate::support::Fixture;

const TIMEOUT: Duration = Duration::from_secs(5);

fn repo() -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "base\n").unwrap();
    fixture.commit_at("initial", 1_700_000_000);
    fixture
}

fn watch(path: &Path) -> (GitWatcher, Receiver<GitChange>) {
    let git_dir = discover(path).unwrap().git_dir;
    let (send, receive) = mpsc::channel();
    let watcher = GitWatcher::new(&git_dir, move |change| {
        let _ = send.send(change);
    })
    .unwrap();
    (watcher, receive)
}

#[test]
fn a_commit_reports_head_index_and_refs() {
    let fixture = repo();
    let (_watcher, events) = watch(&fixture.root);
    fs::write(fixture.root.join("file.txt"), "next\n").unwrap();
    fixture.commit_at("next", 1_700_000_001);
    assert_eq!(
        events.recv_timeout(TIMEOUT).unwrap(),
        GitChange {
            head: true,
            index: true,
            refs: true,
            sequence: false,
        }
    );
}

#[test]
fn staging_reports_the_index_only() {
    let fixture = repo();
    let (_watcher, events) = watch(&fixture.root);
    fs::write(fixture.root.join("file.txt"), "staged\n").unwrap();
    fixture.git(&["add", "--", "file.txt"]);
    assert_eq!(
        events.recv_timeout(TIMEOUT).unwrap(),
        GitChange {
            index: true,
            ..GitChange::default()
        }
    );
}

#[test]
fn creating_a_branch_reports_refs() {
    let fixture = repo();
    let (_watcher, events) = watch(&fixture.root);
    fixture.git(&["branch", "topic/nested"]);
    assert_eq!(
        events.recv_timeout(TIMEOUT).unwrap(),
        GitChange {
            refs: true,
            ..GitChange::default()
        }
    );
}

#[test]
fn a_stopped_merge_reports_a_sequence() {
    let fixture = repo();
    fixture.git(&["switch", "-c", "topic"]);
    fs::write(fixture.root.join("file.txt"), "topic\n").unwrap();
    fixture.commit_at("topic", 1_700_000_001);
    fixture.git(&["switch", "main"]);
    fs::write(fixture.root.join("file.txt"), "main\n").unwrap();
    fixture.commit_at("main", 1_700_000_002);
    let (_watcher, events) = watch(&fixture.root);
    assert!(!fixture.git_output(&["merge", "topic"]).status.success());
    assert!(fixture.root.join(".git/MERGE_HEAD").is_file());
    assert!(events.recv_timeout(TIMEOUT).unwrap().sequence);
}

#[test]
fn a_burst_of_writes_is_coalesced_into_one_event() {
    let fixture = repo();
    let (_watcher, events) = watch(&fixture.root);
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    let refs = fixture.root.join(".git/refs/tags");
    for i in 0..20 {
        fs::write(refs.join(format!("tag-{i}")), &oid).unwrap();
    }
    assert_eq!(
        events.recv_timeout(TIMEOUT).unwrap(),
        GitChange {
            refs: true,
            ..GitChange::default()
        }
    );
    assert!(matches!(
        events.recv_timeout(Duration::from_millis(600)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
}

#[test]
fn dropping_the_watcher_stops_callbacks() {
    let fixture = repo();
    let (watcher, events) = watch(&fixture.root);
    fixture.git(&["branch", "before"]);
    assert!(events.recv_timeout(TIMEOUT).unwrap().refs);
    drop(watcher);
    fixture.git(&["branch", "after"]);
    assert!(matches!(
        events.recv_timeout(TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn a_linked_worktree_sees_a_ref_updated_in_the_main_worktree() {
    let fixture = repo();
    let linked = fixture.root.with_file_name("linked");
    fixture.git(&["worktree", "add", "-b", "linked", linked.to_str().unwrap()]);
    let (_watcher, events) = watch(&linked);
    fixture.git(&["branch", "topic"]);
    assert_eq!(
        events.recv_timeout(TIMEOUT).unwrap(),
        GitChange {
            refs: true,
            ..GitChange::default()
        }
    );
}
