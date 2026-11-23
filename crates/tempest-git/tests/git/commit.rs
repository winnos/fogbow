use std::{fs, path::Path};

use tempest_git::GitError;

use crate::support::Fixture;

#[test]
fn commits_only_the_index_with_the_exact_message() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "base\n").unwrap();
    fixture.commit_all("base");
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    fs::write(fixture.root.join("f"), "worktree\n").unwrap();
    let message = "Tiếng Việt  \n\nA body.\n\n";

    repo.commit(message).unwrap();
    let object = fixture.git(&["cat-file", "commit", "HEAD"]);
    let body = object.windows(2).position(|pair| pair == b"\n\n").unwrap() + 2;
    assert_eq!(&object[body..], message.as_bytes());
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"staged\n");
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"worktree\n");
}

#[test]
fn commits_on_an_unborn_branch() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "new\n").unwrap();
    let repo = fixture.open(&fixture.root);
    assert!(repo.status().unwrap().head.oid.is_none());
    repo.stage(&[Path::new("f")]).unwrap();
    repo.commit("first commit").unwrap();
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%s"]),
        b"first commit\n"
    );
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"new\n");
}

#[test]
fn reports_success_when_a_post_commit_hook_revokes_trust() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    let repo = fixture.open(&fixture.root);
    repo.stage(&[Path::new("f")]).unwrap();
    fixture.hook("post-commit", "printf '[]' > ../settings/trust.json");

    let result = repo.commit("published");
    assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), b"published\n");
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"staged\n");
    assert!(result.is_ok(), "{result:?}");
    assert!(matches!(repo.status(), Err(GitError::Untrusted)));
}

#[test]
fn reports_nothing_staged_and_an_empty_message() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "base\n").unwrap();
    fixture.commit_all("base");
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.commit("no changes"),
        Err(GitError::Failed { .. })
    ));
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);

    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    assert!(
        matches!(repo.commit(""), Err(GitError::Failed { stderr, .. }) if stderr.contains("empty commit message"))
    );
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
}

#[test]
fn reports_hook_stderr_and_leaves_head_unchanged() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "base\n").unwrap();
    fixture.commit_all("base");
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    repo.stage(&[Path::new("f")]).unwrap();
    fixture.hook(
        "pre-commit",
        "echo 'pre-commit rejected this commit' >&2\nexit 1",
    );

    assert!(
        matches!(repo.commit("try"), Err(GitError::Failed { stderr, .. }) if stderr.contains("pre-commit rejected this commit"))
    );
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
}
