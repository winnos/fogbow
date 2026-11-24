use std::fs;

use tempest_git::{Branch, GitError};

use crate::support::Fixture;

#[test]
fn lists_local_branches_and_marks_the_current_one() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert!(repo.branches().unwrap().is_empty());

    fixture.git(&["commit", "--allow-empty", "-m", "initial"]);
    fixture.git(&["branch", "feature/é"]);
    let oid = repo.status().unwrap().head.oid.unwrap();
    assert_eq!(
        repo.branches().unwrap(),
        [
            Branch {
                name: "feature/é".into(),
                oid: oid.clone(),
                current: false
            },
            Branch {
                name: "main".into(),
                oid,
                current: true
            },
        ]
    );
    fixture.git(&["switch", "--detach"]);
    let detached = repo.branches().unwrap();
    assert_eq!(detached.len(), 2);
    assert!(detached.iter().all(|branch| !branch.current));
}

#[test]
fn switches_to_the_local_branch_when_a_tag_has_the_same_name() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "main\n").unwrap();
    fixture.commit_all("main");
    fixture.git(&["tag", "some/topic"]);
    fixture.git(&["switch", "-c", "some/topic"]);
    fs::write(fixture.root.join("f"), "topic\n").unwrap();
    fixture.commit_all("topic");
    fixture.git(&["switch", "main"]);

    let repo = fixture.open(&fixture.root);
    assert!(
        repo.branches()
            .unwrap()
            .iter()
            .any(|branch| branch.name == "some/topic")
    );
    repo.switch("some/topic").unwrap();
    assert_eq!(
        repo.status().unwrap().head.branch.as_deref(),
        Some("some/topic")
    );
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"topic\n");
}

#[test]
fn refuses_to_overwrite_dirty_files_or_switch_to_invalid_names() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "main\n").unwrap();
    fixture.commit_all("main");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(fixture.root.join("f"), "other\n").unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    fs::write(fixture.root.join("f"), "local edit\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let before = repo.status().unwrap();

    fs::remove_file(&fixture.marker).unwrap();
    assert!(matches!(
        repo.switch("--discard-changes"),
        Err(GitError::Failed { code: None, .. })
    ));
    assert!(!fixture.marker.exists());
    assert!(matches!(
        repo.switch("unknown"),
        Err(GitError::Failed { code: None, .. })
    ));
    assert!(
        matches!(repo.switch("other"), Err(GitError::Failed { stderr, .. }) if stderr.contains("would be overwritten"))
    );
    assert_eq!(repo.status().unwrap(), before);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"local edit\n");
}
