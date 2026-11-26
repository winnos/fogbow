use std::{fs, path::Path};

use tempest_git::GitError;

use crate::support::Fixture;

fn committed() -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "base\n").unwrap();
    fixture.commit_at("parent", 1_700_000_000);
    fs::write(fixture.root.join("f"), "first\n").unwrap();
    fixture.commit_at("original message", 1_700_000_001);
    fixture
}

#[test]
fn amend_replaces_the_message_and_keeps_the_parent() {
    let fixture = committed();
    let before = fixture.git(&["rev-parse", "HEAD"]);
    let parent = fixture.git(&["rev-parse", "HEAD^"]);
    let repo = fixture.open(&fixture.root);
    repo.commit_amend("edited message").unwrap();
    assert_ne!(fixture.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(fixture.git(&["rev-parse", "HEAD^"]), parent);
    assert_eq!(
        repo.head_message().unwrap().as_deref(),
        Some("edited message")
    );
}

#[test]
fn amend_includes_newly_staged_changes() {
    let fixture = committed();
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    fs::write(fixture.root.join("f"), "worktree\n").unwrap();
    repo.commit_amend("updated content").unwrap();
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"staged\n");
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"worktree\n");
}

#[test]
fn amend_with_nothing_staged_rewrites_only_the_message() {
    let fixture = committed();
    let tree = fixture.git(&["rev-parse", "HEAD^{tree}"]);
    let repo = fixture.open(&fixture.root);
    assert!(repo.status().unwrap().entries.is_empty());
    repo.commit_amend("only the message").unwrap();
    assert_eq!(fixture.git(&["rev-parse", "HEAD^{tree}"]), tree);
    assert_eq!(
        repo.head_message().unwrap().as_deref(),
        Some("only the message")
    );
}

#[test]
fn a_rejecting_commit_msg_hook_fails_the_amend() {
    let fixture = committed();
    let before = fixture.git(&["rev-parse", "HEAD"]);
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    fixture.hook("commit-msg", "echo 'amend message rejected' >&2\nexit 1");
    assert!(
        matches!(repo.commit_amend("blocked"), Err(GitError::Failed { stderr, .. }) if stderr.contains("amend message rejected"))
    );
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
}

#[test]
fn amend_before_the_first_commit_fails() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    assert!(matches!(
        repo.commit_amend("unborn"),
        Err(GitError::Failed { .. })
    ));
    assert_eq!(repo.head_message().unwrap(), None);
    assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
}

#[test]
fn head_message_is_none_before_the_first_commit() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.head_message().unwrap(), None);
}

#[test]
fn a_multi_line_vietnamese_message_round_trips() {
    let fixture = committed();
    let repo = fixture.open(&fixture.root);
    let message = "\nTiếng Việt  \n\nDòng thứ hai.\n\n";
    repo.commit_amend(message).unwrap();
    assert_eq!(repo.head_message().unwrap().as_deref(), Some(message));
}

#[test]
fn lines_starting_with_a_hash_are_kept() {
    let fixture = committed();
    let repo = fixture.open(&fixture.root);
    let message = "# đầu đề\n\n# nội dung";
    repo.commit_amend(message).unwrap();
    assert_eq!(repo.head_message().unwrap().as_deref(), Some(message));
}
