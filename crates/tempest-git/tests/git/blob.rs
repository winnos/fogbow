use std::{fs, path::Path};

use tempest_git::{
    GitError,
    Revision::{Head, Index},
};

use crate::support::Fixture;

const INITIAL_DATE: i64 = 1_700_000_000;

#[test]
fn head_and_index_blobs_differ_after_staging() {
    let fixture = Fixture::new();
    let file = fixture.root.join("file");
    fs::write(&file, b"head\0\r\n").unwrap();
    fixture.commit_at("initial", INITIAL_DATE);
    fs::write(&file, b"index").unwrap();
    fixture.git(&["add", "file"]);
    fs::write(&file, b"worktree").unwrap();
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.read_blob(Head, &file).unwrap().as_deref(),
        Some(&b"head\0\r\n"[..])
    );
    assert_eq!(
        repo.read_blob(Index, &file).unwrap().as_deref(),
        Some(&b"index"[..])
    );
}

#[test]
fn an_absent_path_is_none() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file"), b"data").unwrap();
    fixture.commit_at("initial", INITIAL_DATE);
    fs::write(fixture.root.join("untracked"), b"data").unwrap();
    let repo = fixture.open(&fixture.root);
    for revision in [Head, Index] {
        for path in ["missing", "untracked"] {
            assert_eq!(repo.read_blob(revision, Path::new(path)).unwrap(), None);
        }
    }
}

#[test]
fn an_unborn_head_is_none() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file"), []).unwrap();
    fixture.git(&["add", "file"]);
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.read_blob(Head, Path::new("file")).unwrap(), None);
    assert_eq!(
        repo.read_blob(Index, Path::new("file")).unwrap(),
        Some(Vec::new())
    );
}

#[test]
fn a_path_with_glob_characters_is_literal() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file[1].txt"), b"literal").unwrap();
    fs::write(fixture.root.join("file1.txt"), b"glob match").unwrap();
    fixture.commit_at("initial", INITIAL_DATE);
    let repo = fixture.open(&fixture.root);
    for revision in [Head, Index] {
        assert_eq!(
            repo.read_blob(revision, Path::new("file[1].txt"))
                .unwrap()
                .as_deref(),
            Some(&b"literal"[..])
        );
        assert_eq!(
            repo.read_blob(revision, Path::new("file?.txt")).unwrap(),
            None
        );
    }
}

#[test]
fn a_conflicted_path_has_no_stage_zero_index_blob() {
    let fixture = Fixture::new();
    let file = fixture.root.join("file");
    fs::write(&file, b"base\n").unwrap();
    fixture.commit_at("initial", INITIAL_DATE);
    fixture.git(&["switch", "-c", "other"]);
    fs::write(&file, b"theirs\n").unwrap();
    fixture.commit_at("theirs", INITIAL_DATE + 1);
    fixture.git(&["switch", "main"]);
    fs::write(&file, b"ours\n").unwrap();
    fixture.commit_at("ours", INITIAL_DATE + 2);
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.read_blob(Index, &file).unwrap(), None);
    assert_eq!(
        repo.read_blob(Head, &file).unwrap().as_deref(),
        Some(&b"ours\n"[..])
    );
}

#[test]
fn a_project_below_the_worktree_resolves_paths() {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("file"), b"project").unwrap();
    fs::write(fixture.root.join("file"), b"root").unwrap();
    fixture.commit_at("initial", INITIAL_DATE);
    fixture.trust(&fixture.root);
    let repo = fixture.open(&project);
    for revision in [Head, Index] {
        for path in [project.join("file"), "project/file".into()] {
            assert_eq!(
                repo.read_blob(revision, &path).unwrap().as_deref(),
                Some(&b"project"[..])
            );
        }
    }
}

#[test]
fn reads_a_blob_at_a_commit_and_reports_a_missing_path_as_none() {
    let f = Fixture::new();
    let path = Path::new("file[1]");
    fs::write(f.root.join(path), b"old\0bytes\r\n").unwrap();
    f.commit_all("add literal path");
    let old = f.git_text(&["rev-parse", "HEAD"]);
    fs::remove_file(f.root.join(path)).unwrap();
    fs::write(f.root.join("file1"), b"glob match").unwrap();
    f.commit_all("delete literal path");
    let new = f.git_text(&["rev-parse", "HEAD"]);
    let repo = f.open(&f.root);
    assert_eq!(
        repo.read_commit_blob(&old, &f.root.join(path))
            .unwrap()
            .as_deref(),
        Some(&b"old\0bytes\r\n"[..])
    );
    assert_eq!(repo.read_commit_blob(&new, path).unwrap(), None);
}

#[test]
fn read_commit_blob_rejects_outside_paths_and_invalid_ids() {
    let f = Fixture::new();
    let oid = f.commit_file("file", "base\n", "base");
    let repo = f.open(&f.root);
    fs::remove_file(&f.marker).unwrap();
    for path in [Path::new("../outside"), f.root.parent().unwrap()] {
        assert!(matches!(
            repo.read_commit_blob(&oid, path),
            Err(GitError::OutsideProject)
        ));
    }
    for name in ["HEAD", "--all", &oid[..12]] {
        assert!(matches!(
            repo.read_commit_blob(name, Path::new("file")),
            Err(GitError::Failed { code: None, .. })
        ));
    }
    assert!(!f.marker.exists());
}
