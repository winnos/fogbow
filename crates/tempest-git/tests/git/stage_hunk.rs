use std::{fs, path::Path};

use tempest_diff::FileDiff;
use tempest_git::{DiffTarget, GitError, Repository};

use crate::support::Fixture;

const EDITS: [usize; 3] = [8, 24, 40];

fn contents(edits: &[usize]) -> String {
    (0..48)
        .map(|line| {
            if edits.contains(&line) {
                format!("edited {line} \n")
            } else {
                format!("original {line}\n")
            }
        })
        .collect()
}

fn diff(repo: &Repository, target: DiffTarget, path: &str) -> FileDiff {
    let mut files = repo.diff(target, Some(Path::new(path))).unwrap();
    assert_eq!(files.len(), 1);
    files.pop().unwrap()
}

fn modified_file(fixture: &Fixture, path: &str, before: &str, after: &str) {
    fs::write(fixture.root.join(path), before).unwrap();
    fixture.commit_all("base");
    fs::write(fixture.root.join(path), after).unwrap();
}

#[test]
fn stages_only_the_middle_hunk_and_unstages_it() {
    let fixture = Fixture::new();
    let path = "file\t\"é.txt";
    modified_file(&fixture, path, &contents(&[]), &contents(&EDITS));
    let repo = fixture.open(&fixture.root);
    let original = diff(&repo, DiffTarget::WorktreeVsIndex, path);
    repo.stage_hunk(&original, 1).unwrap();

    let staged = diff(&repo, DiffTarget::IndexVsHead, path);
    assert_eq!(staged.hunks, original.hunks[1..2]);
    assert_eq!(
        diff(&repo, DiffTarget::WorktreeVsIndex, path).hunks,
        [original.hunks[0].clone(), original.hunks[2].clone()]
    );
    assert_eq!(
        fixture.git(&["show", &format!(":{path}")]),
        contents(&[24]).as_bytes()
    );

    repo.unstage_hunk(&staged, 0).unwrap();
    assert!(repo.diff(DiffTarget::IndexVsHead, None).unwrap().is_empty());
    assert_eq!(diff(&repo, DiffTarget::WorktreeVsIndex, path), original);
    assert_eq!(
        fs::read(fixture.root.join(path)).unwrap(),
        contents(&EDITS).as_bytes()
    );
}

#[test]
fn chooses_the_second_of_two_hunks_with_identical_context() {
    let fixture = Fixture::new();
    let block = "same 1\nsame 2\nsame 3\nold\nsame 4\nsame 5\nsame 6\n";
    let gap = "gap\n".repeat(16);
    let before = format!("{block}{gap}{block}");
    let after = before.replace("old\n", "new\n");
    modified_file(&fixture, "f", &before, &after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex, "f");
    assert_eq!(file.hunks[0].lines, file.hunks[1].lines);
    repo.stage_hunk(&file, 1).unwrap();
    let expected = format!("{block}{gap}{}", block.replace("old\n", "new\n"));
    assert_eq!(fixture.git(&["show", ":f"]), expected.as_bytes());
}

#[test]
fn unstages_the_right_hunk_after_an_earlier_hunk_shifts_its_start() {
    let fixture = Fixture::new();
    let before = contents(&[]);
    let after = format!("extra\n{}", contents(&[24]));
    modified_file(&fixture, "f", &before, &after);
    let repo = fixture.open(&fixture.root);
    repo.stage(&[Path::new("f")]).unwrap();
    let file = diff(&repo, DiffTarget::IndexVsHead, "f");
    assert_ne!(file.hunks[1].old_start, file.hunks[1].new_start);
    repo.unstage_hunk(&file, 1).unwrap();
    assert_eq!(
        fixture.git(&["show", ":f"]),
        format!("extra\n{before}").as_bytes()
    );
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), after.as_bytes());
}

#[test]
fn preserves_content_without_a_final_newline_and_ignores_whitespace_fix() {
    let fixture = Fixture::new();
    modified_file(&fixture, "f", "before", "after  ");
    fixture.git(&["config", "apply.whitespace", "fix"]);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex, "f");
    repo.stage_hunk(&file, 0).unwrap();
    assert_eq!(fixture.git(&["show", ":f"]), b"after  ");
    let file = diff(&repo, DiffTarget::IndexVsHead, "f");
    repo.unstage_hunk(&file, 0).unwrap();
    assert_eq!(fixture.git(&["show", ":f"]), b"before");
}

#[test]
fn stages_crlf_without_normalizing_unattributed_files() {
    check_crlf(false);
}

#[test]
fn stages_normalized_bytes_with_text_eol_crlf() {
    check_crlf(true);
}

fn check_crlf(normalized: bool) {
    let fixture = Fixture::new();
    if normalized {
        fs::write(fixture.root.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    }
    let before = contents(&[]).replace('\n', "\r\n");
    let after = contents(&EDITS).replace('\n', "\r\n");
    modified_file(&fixture, "f.txt", &before, &after);
    let repo = fixture.open(&fixture.root);
    let file = diff(&repo, DiffTarget::WorktreeVsIndex, "f.txt");
    repo.stage_hunk(&file, 1).unwrap();
    let expected = contents(&[24]);
    let expected = if normalized {
        expected
    } else {
        expected.replace('\n', "\r\n")
    };
    assert_eq!(fixture.git(&["show", ":f.txt"]), expected.as_bytes());
    let unstaged = diff(&repo, DiffTarget::WorktreeVsIndex, "f.txt");
    assert_eq!(
        unstaged.hunks,
        [file.hunks[0].clone(), file.hunks[2].clone()]
    );
    assert_eq!(
        fs::read(fixture.root.join("f.txt")).unwrap(),
        after.as_bytes()
    );
}

#[test]
fn rejects_a_stale_blob_even_when_the_patch_context_still_matches() {
    let fixture = Fixture::new();
    modified_file(&fixture, "f", &contents(&[]), &contents(&[24]));
    let repo = fixture.open(&fixture.root);
    let stage = diff(&repo, DiffTarget::WorktreeVsIndex, "f");
    repo.stage_hunk(&stage, 0).unwrap();
    let unstage = diff(&repo, DiffTarget::IndexVsHead, "f");

    fs::write(fixture.root.join("f"), contents(&[8])).unwrap();
    fixture.git(&["add", "--", "f"]);
    assert!(matches!(
        repo.stage_hunk(&stage, 0),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fixture.git(&["show", ":f"]), contents(&[8]).as_bytes());

    fs::write(fixture.root.join("f"), contents(&[8, 24])).unwrap();
    fixture.git(&["add", "--", "f"]);
    assert!(matches!(
        repo.unstage_hunk(&unstage, 0),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fixture.git(&["show", ":f"]), contents(&[8, 24]).as_bytes());
}

#[test]
fn rejects_added_deleted_renamed_binary_and_mode_changed_files() {
    let fixture = Fixture::new();
    for path in ["deleted", "renamed", "mode"] {
        fs::write(fixture.root.join(path), format!("{path} before\n")).unwrap();
    }
    fs::write(fixture.root.join("binary"), b"before\0").unwrap();
    fixture.commit_all("base");
    fixture.git(&["mv", "renamed", "new-name"]);
    fs::remove_file(fixture.root.join("deleted")).unwrap();
    fs::write(fixture.root.join("added"), "new\n").unwrap();
    fs::write(fixture.root.join("binary"), b"after\0").unwrap();
    fs::write(fixture.root.join("mode"), "mode after\n").unwrap();
    fixture.git(&["add", "-A"]);
    fixture.git(&["update-index", "--chmod=+x", "mode"]);

    let repo = fixture.open(&fixture.root);
    let files = repo.diff(DiffTarget::IndexVsHead, None).unwrap();
    assert_eq!(files.len(), 5);
    for file in &files {
        assert!(matches!(
            repo.stage_hunk(file, 0),
            Err(GitError::HunkUnsupported(_))
        ));
        assert!(matches!(
            repo.unstage_hunk(file, 0),
            Err(GitError::HunkUnsupported(_))
        ));
    }
    assert_eq!(repo.diff(DiffTarget::IndexVsHead, None).unwrap(), files);
}
