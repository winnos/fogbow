use std::{fs, path::Path};

use tempest_git::{Cancel, GitError, PathChange};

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

#[test]
fn details_list_the_body_committer_and_changed_files() {
    let f = Fixture::new();
    let path = "file\twith\na newline";
    let base = f.commit_file(path, "base\n", "base");
    f.git(&["config", "user.name", "Tempest Committer"]);
    fs::write(f.root.join(path), "edit\n").unwrap();
    f.commit_at(
        "subject\n\nfirst body line\nsecond body line",
        1_700_000_123,
    );
    let oid = f.git_text(&["rev-parse", "HEAD"]);
    f.commit_file("later", "later\n", "later");

    let repo = f.open(&f.root);
    let details = repo.commit_details(&oid, &Cancel::new()).unwrap();
    assert_eq!(details.summary.oid, oid);
    assert_eq!(details.summary.subject, "subject");
    assert_eq!(details.body, "first body line\nsecond body line\n");
    assert_eq!(details.committer_name, "Tempest Committer");
    assert_eq!(details.committer_time, 1_700_000_123);
    let [file] = details.files.as_slice() else {
        panic!("expected one changed file: {:?}", details.files);
    };
    assert_eq!(file.path, Path::new(path));
    assert_eq!(file.change, PathChange::Modified);
    assert_eq!(file.left.as_deref(), Some(base.as_str()));
    assert_eq!(file.right, oid);
}

#[test]
fn details_report_a_rename_with_its_previous_path() {
    let f = Fixture::new();
    let base = f.commit_file("old", "stay the same\n", "base");
    f.git(&["mv", "old", "new"]);
    f.commit_all("rename");
    let oid = f.git_text(&["rev-parse", "HEAD"]);
    let details = f
        .open(&f.root)
        .commit_details(&oid, &Cancel::new())
        .unwrap();
    let [file] = details.files.as_slice() else {
        panic!("expected one renamed file: {:?}", details.files);
    };
    assert_eq!(file.change, PathChange::Renamed);
    assert_eq!(file.path, Path::new("new"));
    assert_eq!(file.previous_path.as_deref(), Some(Path::new("old")));
    assert_eq!(file.left.as_deref(), Some(base.as_str()));
    assert_eq!(file.right, oid);
}

#[test]
fn details_of_a_root_commit_have_no_left_side() {
    let f = Fixture::new();
    let oid = f.commit_file("root", "root\n", "root commit");
    f.git(&["config", "log.showRoot", "false"]);
    let details = f
        .open(&f.root)
        .commit_details(&oid, &Cancel::new())
        .unwrap();
    assert!(details.summary.parents.is_empty());
    assert!(details.body.is_empty());
    let [file] = details.files.as_slice() else {
        panic!("expected one added file: {:?}", details.files);
    };
    assert_eq!(file.path, Path::new("root"));
    assert_eq!(file.change, PathChange::Added);
    assert_eq!(file.left, None);
    assert_eq!(file.right, oid);
}

#[test]
fn details_of_a_merge_diff_against_the_first_parent() {
    let f = Fixture::new();
    f.commit_file("common", "base\n", "base");
    f.git(&["switch", "-c", "side"]);
    let side = f.commit_file("side", "side\n", "side");
    f.git(&["switch", "main"]);
    let main = f.commit_file("main", "main\n", "main");
    f.git(&["merge", "--no-ff", "side", "-m", "merge side"]);
    let oid = f.git_text(&["rev-parse", "HEAD"]);
    let details = f
        .open(&f.root)
        .commit_details(&oid, &Cancel::new())
        .unwrap();
    assert_eq!(details.summary.parents, [main.clone(), side]);
    let [file] = details.files.as_slice() else {
        panic!("expected only the change from side: {:?}", details.files);
    };
    assert_eq!(file.path, Path::new("side"));
    assert_eq!(file.change, PathChange::Added);
    assert_eq!(file.left.as_deref(), Some(main.as_str()));
    assert_eq!(file.right, oid);
}

#[test]
fn details_reject_a_name_that_is_not_a_full_commit_id() {
    let f = Fixture::new();
    let oid = f.commit_file("file", "base\n", "base");
    let repo = f.open(&f.root);
    fs::remove_file(&f.marker).unwrap();
    for name in ["HEAD", "--all", &oid[..12]] {
        assert!(matches!(
            repo.commit_details(name, &Cancel::new()),
            Err(GitError::Failed { code: None, .. })
        ));
    }
    assert!(!f.marker.exists());
}

#[test]
fn details_of_empty_commit_have_no_changed_files() {
    let f = Fixture::new();
    f.git(&["commit", "--allow-empty", "-m", "empty"]);
    let oid = f.git_text(&["rev-parse", "HEAD"]);
    let details = f
        .open(&f.root)
        .commit_details(&oid, &Cancel::new())
        .unwrap();
    assert_eq!(details.summary.subject, "empty");
    assert!(details.files.is_empty());
}
