use std::{fs, path::Path};

use tempest_diff::{FileDiff, LineKind};
use tempest_git::{DiffTarget, GitError, Repository};

use crate::support::Fixture;

fn modified(before: &str, after: &str) -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), before).unwrap();
    fixture.commit_at("base", 1_700_000_000);
    fs::write(fixture.root.join("f"), after).unwrap();
    fixture
}

fn diff(repo: &Repository, target: DiffTarget) -> FileDiff {
    let mut files = repo.diff(target, Some(Path::new("f"))).unwrap();
    assert_eq!(files.len(), 1);
    files.pop().unwrap()
}

fn line(file: &FileDiff, kind: LineKind, content: &str) -> usize {
    file.hunks[0]
        .lines
        .iter()
        .position(|line| line.kind == kind && line.content == content.as_bytes())
        .unwrap()
}

fn assert_contents(fixture: &Fixture, index: &str, worktree: &str) {
    assert_eq!(fixture.git(&["show", ":f"]), index.as_bytes());
    assert_eq!(
        fs::read(fixture.root.join("f")).unwrap(),
        worktree.as_bytes()
    );
}

#[test]
fn stage_one_of_three_added_lines() {
    let after = "start\none\ntwo\nthree\nend\n";
    let fixture = modified("start\nend\n", after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(&file, 0, &[line(&file, LineKind::Added, "two\n")])
        .unwrap();
    assert_contents(&fixture, "start\ntwo\nend\n", after);
}

#[test]
fn stage_one_removed_line() {
    let after = "start\nend\n";
    let fixture = modified("start\none\ntwo\nthree\nend\n", after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(&file, 0, &[line(&file, LineKind::Removed, "two\n")])
        .unwrap();
    assert_contents(&fixture, "start\none\nthree\nend\n", after);
}

#[test]
fn unstage_one_line_of_a_staged_hunk() {
    let after = "start\nnew 1\nnew 2\nend\n";
    let fixture = modified("start\nold 1\nold 2\nend\n", after);
    let repo = fixture.open(&fixture.root);
    for (kind, content, expected) in [
        (LineKind::Added, "new 1\n", "start\nnew 2\nend\n"),
        (
            LineKind::Removed,
            "old 2\n",
            "start\nold 2\nnew 1\nnew 2\nend\n",
        ),
    ] {
        repo.stage(&[Path::new("f")]).unwrap();
        let file = diff(&repo, DiffTarget::IndexVsHead);
        repo.unstage_lines(&file, 0, &[line(&file, kind, content)])
            .unwrap();
        assert_contents(&fixture, expected, after);
    }
}

#[test]
fn staging_the_rest_matches_the_worktree() {
    let after = "start\nnew 1\nnew 2\nend\n";
    let fixture = modified("start\nold 1\nold 2\nend\n", after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(
        &file,
        0,
        &[
            line(&file, LineKind::Added, "new 2\n"),
            line(&file, LineKind::Removed, "old 1\n"),
        ],
    )
    .unwrap();
    assert_contents(&fixture, "start\nold 2\nnew 2\nend\n", after);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    let remaining: Vec<_> = file.hunks[0]
        .lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| (line.kind != LineKind::Context).then_some(index))
        .collect();
    repo.stage_lines(&file, 0, &remaining).unwrap();
    assert_contents(&fixture, after, after);
    assert!(
        repo.diff(DiffTarget::WorktreeVsIndex, None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_changed_index_is_a_stale_patch() {
    let before = "start\n".repeat(12);
    let after = format!("{before}one\ntwo\n");
    let fixture = modified(&before, &after);
    let repo = fixture.open(&fixture.root);
    let from_worktree = diff(&repo, DiffTarget::WorktreeVsIndex);
    let selected = [line(&from_worktree, LineKind::Added, "two\n")];
    repo.stage_lines(&from_worktree, 0, &selected).unwrap();
    let from_head = diff(&repo, DiffTarget::IndexVsHead);
    let staged = format!("outside\n{before}two\n");
    fs::write(fixture.root.join("f"), &staged).unwrap();
    fixture.git(&["add", "--", "f"]);
    fs::write(fixture.root.join("f"), &after).unwrap();
    assert!(matches!(
        repo.stage_lines(&from_worktree, 0, &selected),
        Err(GitError::StalePatch)
    ));
    assert!(matches!(
        repo.unstage_lines(&from_head, 0, &[line(&from_head, LineKind::Added, "two\n")]),
        Err(GitError::StalePatch)
    ));
    assert_contents(&fixture, &staged, &after);
}

#[test]
fn binary_and_mode_changes_are_refused() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "before\0").unwrap();
    fs::write(fixture.root.join("mode"), "before\n").unwrap();
    fixture.commit_at("base", 1_700_000_000);
    fs::write(fixture.root.join("f"), "after\0").unwrap();
    fs::write(fixture.root.join("mode"), "after\n").unwrap();
    fixture.git(&["add", "-A"]);
    fixture.git(&["update-index", "--chmod=+x", "mode"]);
    let repo = fixture.open(&fixture.root);
    let files = repo.diff(DiffTarget::IndexVsHead, None).unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| file.binary));
    assert!(files.iter().any(|file| file.mode_changed));
    for file in &files {
        assert!(matches!(
            repo.stage_lines(file, 0, &[0]),
            Err(GitError::HunkUnsupported(_))
        ));
        assert!(matches!(
            repo.unstage_lines(file, 0, &[0]),
            Err(GitError::HunkUnsupported(_))
        ));
    }
    assert_eq!(repo.diff(DiffTarget::IndexVsHead, None).unwrap(), files);
}

#[test]
fn a_crlf_file() {
    let after = "start\r\nnew 1\r\nnew 2\r\nend\r\n";
    let fixture = modified("start\r\nend\r\n", after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(&file, 0, &[line(&file, LineKind::Added, "new 2\r\n")])
        .unwrap();
    assert_contents(&fixture, "start\r\nnew 2\r\nend\r\n", after);
    let file = diff(&repo, DiffTarget::IndexVsHead);
    repo.unstage_lines(&file, 0, &[line(&file, LineKind::Added, "new 2\r\n")])
        .unwrap();
    assert_contents(&fixture, "start\r\nend\r\n", after);
}

#[test]
fn an_empty_blob_and_a_missing_final_newline() {
    let after = "one\ntwo";
    let fixture = modified("", after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(&file, 0, &[line(&file, LineKind::Added, "two")])
        .unwrap();
    assert_contents(&fixture, "two", after);
    let file = diff(&repo, DiffTarget::IndexVsHead);
    repo.unstage_lines(&file, 0, &[line(&file, LineKind::Added, "two")])
        .unwrap();
    assert_contents(&fixture, "", after);
}

#[test]
fn partial_replacement_can_move_a_line_away_from_eof() {
    let fixture = modified("old", "new");
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex);
    repo.stage_lines(&file, 0, &[line(&file, LineKind::Added, "new")])
        .unwrap();
    assert_contents(&fixture, "old\nnew", "new");
    repo.stage(&[Path::new("f")]).unwrap();
    let file = diff(&repo, DiffTarget::IndexVsHead);
    repo.unstage_lines(&file, 0, &[line(&file, LineKind::Removed, "old")])
        .unwrap();
    assert_contents(&fixture, "old\nnew", "new");
}
