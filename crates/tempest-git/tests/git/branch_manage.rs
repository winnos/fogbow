use tempest_git::{DeleteOutcome, GitError, RemoteBranch};

use crate::support::{Fixture, RemoteUrl};

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join("initial.txt"), "initial\n").unwrap();
    fixture.commit_at("Initial commit", 1_735_689_600);
    fixture
}

fn remote_fixture() -> Fixture {
    let fixture = fixture();
    fixture.bare_remote("origin", RemoteUrl::File);
    fixture.git(&["push", "origin", "main", "main:refs/heads/feature/ghi"]);
    fixture.git(&["remote", "set-head", "origin", "main"]);
    fixture
}

#[test]
fn remote_branches_come_from_a_file_remote_without_the_head_alias() {
    let fixture = remote_fixture();
    let oid = fixture.git_text(&["rev-parse", "HEAD"]);
    fixture.bare_remote("origin/team", RemoteUrl::File);
    fixture.git(&["push", "origin/team", "main"]);
    assert_eq!(
        fixture.open(&fixture.root).remote_branches().unwrap(),
        [
            RemoteBranch {
                remote: "origin".into(),
                name: "feature/ghi".into(),
                oid: oid.clone()
            },
            RemoteBranch {
                remote: "origin".into(),
                name: "main".into(),
                oid: oid.clone()
            },
            RemoteBranch {
                remote: "origin/team".into(),
                name: "main".into(),
                oid
            },
        ]
    );
}

#[test]
fn create_from_head_and_from_a_start_point() {
    let fixture = fixture();
    let first = fixture.git_text(&["rev-parse", "HEAD"]);
    std::fs::write(fixture.root.join("initial.txt"), "second\n").unwrap();
    fixture.commit_at("Second commit", 1_735_689_601);
    let last = fixture.git_text(&["rev-parse", "HEAD"]);
    let repo = fixture.open(&fixture.root);
    repo.create_branch("at-head", None).unwrap();
    let head = repo.status().unwrap().head;
    assert_eq!(head.branch.as_deref(), Some("at-head"));
    assert_eq!(head.oid.as_deref(), Some(last.as_str()));
    repo.create_branch("at-first", Some("refs/heads/main~1"))
        .unwrap();
    let head = repo.status().unwrap().head;
    assert_eq!(head.branch.as_deref(), Some("at-first"));
    assert_eq!(head.oid.as_deref(), Some(first.as_str()));
}

#[test]
fn invalid_and_option_like_names_are_refused() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    std::fs::remove_file(&fixture.marker).unwrap();
    for name in ["--discard-changes", "-d", ""] {
        assert!(!repo.check_branch_name(name).unwrap());
        assert!(repo.create_branch(name, None).is_err());
        assert!(repo.checkout_remote("origin", name).is_err());
        assert!(repo.delete_branch(name, true).is_err());
    }
    assert!(!fixture.marker.exists());
    for name in ["bad name", "HEAD", "foo..bar", "hi\0there", "@{-1}"] {
        assert!(!repo.check_branch_name(name).unwrap(), "{name:?}");
    }
    assert!(repo.create_branch("safe", Some("--detach")).is_err());
    assert_eq!(repo.branches().unwrap().len(), 1);
}

#[test]
fn an_existing_name_is_refused() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    assert!(repo.check_branch_name("main").unwrap());
    assert!(matches!(
        repo.create_branch("main", None),
        Err(GitError::Failed { .. })
    ));
    assert_eq!(repo.branches().unwrap().len(), 1);
}

#[test]
fn checkout_remote_creates_a_tracking_branch() {
    let fixture = remote_fixture();
    let repo = fixture.open(&fixture.root);
    repo.checkout_remote("origin", "feature/ghi").unwrap();
    assert_eq!(
        repo.status().unwrap().head.branch.as_deref(),
        Some("feature/ghi")
    );
    let upstream = repo.upstream().unwrap().unwrap();
    assert_eq!(upstream.remote, "origin");
    assert_eq!(upstream.branch, "feature/ghi");
    assert_eq!(upstream.tracking_ref, "refs/remotes/origin/feature/ghi");
}

#[test]
fn checkout_remote_refuses_when_the_local_name_exists() {
    let fixture = remote_fixture();
    fixture.git(&["branch", "feature/ghi"]);
    let repo = fixture.open(&fixture.root);
    let before = repo.branches().unwrap();
    assert!(repo.checkout_remote("origin", "feature/ghi").is_err());
    assert_eq!(repo.branches().unwrap(), before);
}

#[test]
fn delete_a_merged_branch() {
    let fixture = fixture();
    fixture.git(&["branch", "finished"]);
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.delete_branch("finished", false).unwrap(),
        DeleteOutcome::Deleted
    );
    assert_eq!(repo.branches().unwrap().len(), 1);
}

#[test]
fn an_unmerged_branch_reports_not_merged_then_force_deletes() {
    let fixture = fixture();
    fixture.git(&["switch", "-c", "unfinished"]);
    std::fs::write(fixture.root.join("initial.txt"), "unfinished\n").unwrap();
    fixture.commit_at("Unmerged commit", 1_735_689_601);
    fixture.git(&["switch", "main"]);
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.delete_branch("unfinished", false).unwrap(),
        DeleteOutcome::NotMerged
    );
    assert_eq!(repo.branches().unwrap().len(), 2);
    assert_eq!(
        repo.delete_branch("unfinished", true).unwrap(),
        DeleteOutcome::Deleted
    );
    assert_eq!(repo.branches().unwrap().len(), 1);
}

#[test]
fn the_current_branch_is_not_deleted() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    for force in [false, true] {
        assert!(matches!(
            repo.delete_branch("main", force),
            Err(GitError::Failed { stderr, .. }) if stderr.contains("current branch")
        ));
    }
    assert!(repo.branches().unwrap()[0].current);
}

#[test]
fn names_with_slashes_and_vietnamese_letters_round_trip() {
    let fixture = fixture();
    let name = "feature/tiếng-Việt";
    let repo = fixture.open(&fixture.root);
    assert!(repo.check_branch_name(name).unwrap());
    repo.create_branch(name, None).unwrap();
    assert!(
        repo.branches()
            .unwrap()
            .iter()
            .any(|branch| branch.name == name && branch.current)
    );
    repo.switch("main").unwrap();
    repo.switch(name).unwrap();
    assert_eq!(repo.status().unwrap().head.branch.as_deref(), Some(name));
    repo.switch("main").unwrap();
    assert_eq!(
        repo.delete_branch(name, false).unwrap(),
        DeleteOutcome::Deleted
    );
}
