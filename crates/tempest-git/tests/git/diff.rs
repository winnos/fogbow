use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use tempest_diff::{FileChange, FileDiff, LineKind};
use tempest_git::DiffTarget::{IndexVsHead, WorktreeVsHead, WorktreeVsIndex};

use crate::support::Fixture;

fn edit(diff: &FileDiff, kind: LineKind) -> Vec<&[u8]> {
    diff.hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .filter(|line| line.kind == kind)
        .map(|line| line.content.as_slice())
        .collect()
}

#[test]
fn compares_worktree_index_and_head() {
    let fixture = Fixture::new();
    let file = fixture.root.join("file");
    fs::write(&file, "top\nbase\nbottom\n").unwrap();
    fixture.commit_all("initial");
    fs::write(&file, "top\nstaged\nbottom\n").unwrap();
    fixture.git(&["add", "file"]);
    fs::write(&file, "top\nworking\nbottom\n").unwrap();
    fs::write(fixture.root.join("untracked"), "untracked\n").unwrap();

    let repo = fixture.open(&fixture.root);
    for (target, removed, added) in [
        (WorktreeVsIndex, &b"staged\n"[..], &b"working\n"[..]),
        (IndexVsHead, &b"base\n"[..], &b"staged\n"[..]),
        (WorktreeVsHead, &b"base\n"[..], &b"working\n"[..]),
    ] {
        let diffs = repo.diff(target, None).unwrap();
        let [diff] = diffs.as_slice() else {
            panic!("expected one tracked diff, got {diffs:?}");
        };
        assert_eq!(diff.new_path.as_deref(), Some(&b"file"[..]));
        assert_eq!(edit(diff, LineKind::Removed), [removed]);
        assert_eq!(edit(diff, LineKind::Added), [added]);
    }
}

#[test]
fn explicit_filter_and_ancestor_scope_select_the_right_files() {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    for file in ["outside", "project/inside", "project/second"] {
        fs::write(fixture.root.join(file), "initial\n").unwrap();
    }
    fixture.commit_all("initial");
    for file in ["outside", "project/inside", "project/second"] {
        fs::write(fixture.root.join(file), "staged\n").unwrap();
    }
    fixture.git(&["add", "-A"]);
    for file in ["outside", "project/inside", "project/second"] {
        fs::write(fixture.root.join(file), "working\n").unwrap();
    }

    fixture.trust(&fixture.root);
    let repo = fixture.open(&project);
    for target in [WorktreeVsIndex, IndexVsHead, WorktreeVsHead] {
        let diffs = repo.diff(target, None).unwrap();
        let paths: Vec<_> = diffs.iter().map(|diff| diff.new_path.as_deref()).collect();
        assert_eq!(
            paths,
            [Some(&b"project/inside"[..]), Some(&b"project/second"[..])]
        );
        let filtered = repo
            .diff(target, Some(Path::new("project/second")))
            .unwrap();
        assert_eq!(filtered, [diffs[1].clone()]);
    }
}

#[test]
fn preserves_quoted_paths_blank_context_and_full_blob_ids() {
    let fixture = Fixture::new();
    let name = "tab\tand \"quote\".txt";
    let file = fixture.root.join(name);
    fs::write(&file, "top\n\nold\nbottom\n").unwrap();
    fixture.commit_all("initial");
    fs::write(&file, "top\n\nnew\nbottom\n").unwrap();
    fixture.git(&["add", name]);

    let repo = fixture.open(&fixture.root);
    let baseline = repo.diff(IndexVsHead, None).unwrap();
    assert_eq!(baseline.len(), 1);
    let diff = &baseline[0];
    assert_eq!(diff.old_path.as_deref(), Some(name.as_bytes()));
    assert_eq!(diff.new_path.as_deref(), Some(name.as_bytes()));
    assert!(edit(diff, LineKind::Context).contains(&&b"\n"[..]));
    let old = fixture.git(&["rev-parse", &format!("HEAD:{name}")]);
    let new = fixture.git(&["rev-parse", &format!(":{name}")]);
    let index_header = format!(
        "index {}..{} 100644",
        str::from_utf8(&old).unwrap().trim_end(),
        str::from_utf8(&new).unwrap().trim_end()
    );
    assert!(
        diff.header
            .split(|&byte| byte == b'\n')
            .any(|line| line == index_header.as_bytes())
    );

    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.srcPrefix", "source/"),
        ("diff.dstPrefix", "destination/"),
        ("diff.suppressBlankEmpty", "true"),
    ] {
        fixture.git(&["config", key, value]);
    }
    assert_eq!(repo.diff(IndexVsHead, None).unwrap(), baseline);
}

#[test]
fn represents_binary_changes_without_hunks() {
    let fixture = Fixture::new();
    let file = fixture.root.join("file.bin");
    fs::write(&file, b"old\0bytes").unwrap();
    fixture.commit_all("initial");
    fs::write(&file, b"new\0bytes").unwrap();

    let diffs = fixture
        .open(&fixture.root)
        .diff(WorktreeVsIndex, None)
        .unwrap();
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].change, FileChange::Modified);
    assert!(diffs[0].binary);
    assert!(diffs[0].hunks.is_empty());
}

#[test]
fn compares_head_targets_to_the_empty_tree_on_an_unborn_branch() {
    let fixture = Fixture::new();
    let file = fixture.root.join("file");
    fs::write(&file, "staged\n").unwrap();
    fixture.git(&["add", "file"]);
    fs::write(&file, "working\n").unwrap();

    let repo = fixture.open(&fixture.root);
    for (target, added) in [
        (IndexVsHead, &b"staged\n"[..]),
        (WorktreeVsHead, &b"working\n"[..]),
    ] {
        let diffs = repo.diff(target, None).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].change, FileChange::Added);
        assert_eq!(edit(&diffs[0], LineKind::Added), [added]);
    }
}

#[test]
fn never_runs_external_diff_or_textconv() {
    let fixture = Fixture::new();
    for (script, config) in [
        ("external", "diff.external"),
        ("convert", "diff.custom.textconv"),
    ] {
        fs::write(
            fixture.root.join(script),
            format!("#!/bin/sh\n: > {script}.ran\n/bin/cat \"$1\"\n"),
        )
        .unwrap();
        fs::set_permissions(fixture.root.join(script), fs::Permissions::from_mode(0o755)).unwrap();
        fixture.git(&["config", config, &format!("./{script}")]);
    }
    fs::write(fixture.root.join(".gitattributes"), "*.txt diff=custom\n").unwrap();
    let file = fixture.root.join("file.txt");
    fs::write(&file, "original\n").unwrap();
    fixture.commit_all("initial");
    fs::write(&file, "edited\n").unwrap();

    let result = fixture.open(&fixture.root).diff(WorktreeVsIndex, None);
    assert!(!fixture.root.join("external.ran").exists());
    assert!(!fixture.root.join("convert.ran").exists());
    let diffs = result.unwrap();
    assert_eq!(diffs.len(), 1);
    assert_eq!(edit(&diffs[0], LineKind::Added), [b"edited\n"]);
}

#[test]
fn diffs_ordinary_changes_alongside_an_unmerged_path() {
    let fixture = Fixture::new();
    let conflict = fixture.root.join("conflict");
    let ordinary = fixture.root.join("ordinary");
    fs::write(&conflict, "base\n").unwrap();
    fs::write(&ordinary, "base\n").unwrap();
    fixture.commit_all("initial");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(&conflict, "theirs\n").unwrap();
    fixture.commit_all("theirs");
    fixture.git(&["switch", "main"]);
    fs::write(&conflict, "ours\n").unwrap();
    fixture.commit_all("ours");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    fs::write(&ordinary, "staged\n").unwrap();
    fixture.git(&["add", "ordinary"]);
    fs::write(&ordinary, "working\n").unwrap();

    let repo = fixture.open(&fixture.root);
    for (target, expected) in [
        (WorktreeVsIndex, &b"working\n"[..]),
        (IndexVsHead, &b"staged\n"[..]),
        (WorktreeVsHead, &b"working\n"[..]),
    ] {
        let diffs = repo.diff(target, None).unwrap();
        let ordinary = diffs
            .iter()
            .find(|diff| diff.new_path.as_deref() == Some(b"ordinary"))
            .unwrap();
        assert_eq!(edit(ordinary, LineKind::Added), [expected]);
        if target != WorktreeVsHead {
            assert_eq!(diffs.len(), 1);
            assert!(
                repo.diff(target, Some(Path::new("conflict")))
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
