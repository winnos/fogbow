use std::{fs, io::ErrorKind, path::Path};

use tempest_git::{Cancel, GitError, PathChange};
use tempest_process::ProcessError;

use crate::support::Fixture;

#[test]
fn path_file_history_follows_renames_and_pages_by_commit() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "line one\nline two\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    f.git(&["mv", "old", "new"]);
    f.commit_at("rename", 1_700_000_002);
    fs::write(f.root.join("new"), "line one\nchanged\n").unwrap();
    f.commit_at("edit", 1_700_000_003);
    let repo = f.open(&f.root);
    let history = repo.file_history(Path::new("new"), 0, 10).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["edit", "rename", "create"]
    );
    assert_eq!(history[0].change, PathChange::Modified);
    assert_eq!(history[1].change, PathChange::Renamed);
    assert_eq!(history[1].path, Path::new("new"));
    assert_eq!(history[1].previous_path.as_deref(), Some(Path::new("old")));
    assert_eq!(history[2].path, Path::new("old"));
    assert_eq!(history[2].change, PathChange::Added);
    assert_eq!(
        repo.file_history(Path::new("new"), 1, 1).unwrap(),
        history[1..2]
    );
    assert_eq!(
        repo.file_history(Path::new("new"), 2, 1).unwrap(),
        history[2..]
    );
    assert!(
        repo.file_history(Path::new("missing"), 0, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn path_file_history_keeps_literal_special_path_bytes() {
    let f = Fixture::new();
    let path = Path::new(": mixed 名前.txt");
    fs::write(f.root.join(path), "one\n").unwrap();
    f.commit_all("create");
    let history = f.open(&f.root).file_history(path, 0, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].path, path);
}

#[test]
fn path_folder_history_excludes_siblings() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("folder")).unwrap();
    fs::create_dir(f.root.join("sibling")).unwrap();
    fs::write(f.root.join("folder/one"), "one\n").unwrap();
    fs::write(f.root.join("folder/two"), "two\n").unwrap();
    fs::write(f.root.join("sibling/extra"), "extra\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    fs::remove_file(f.root.join("folder/one")).unwrap();
    f.commit_at("remove one", 1_700_000_002);
    let repo = f.open(&f.root);
    let history = repo.folder_history(Path::new("folder"), 0, 10).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].change, PathChange::Deleted);
    assert_eq!(history[0].path, Path::new("folder/one"));
    assert!(
        history[1..]
            .iter()
            .all(|entry| entry.change == PathChange::Added)
    );
    assert!(history.iter().all(|entry| entry.path.starts_with("folder")));
    assert_eq!(
        repo.folder_history(Path::new("folder"), 1, 1).unwrap(),
        history[1..]
    );
}

#[test]
fn path_folder_history_ignores_configured_follow() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "one\ntwo\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    f.git(&["mv", "old", "folder"]);
    f.commit_at("rename", 1_700_000_002);
    fs::remove_file(f.root.join("folder")).unwrap();
    fs::create_dir(f.root.join("folder")).unwrap();
    fs::write(f.root.join("folder/one"), "fresh\n").unwrap();
    f.commit_at("folder", 1_700_000_003);
    f.git(&["config", "log.follow", "true"]);
    let repo = f.open(&f.root);
    let history = repo.folder_history(Path::new("folder"), 0, 10).unwrap();
    assert_eq!(history.len(), 3);
    assert!(history.iter().all(|entry| entry.path.starts_with("folder")));
    assert_eq!(history[2].change, PathChange::Added);
    assert_eq!(history[2].commit.subject, "rename");
}

#[test]
fn path_history_uses_worktree_paths_for_a_project_opened_in_a_subfolder() {
    let f = Fixture::new();
    let project = f.root.join("package");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("file"), "tracked\n").unwrap();
    f.commit_all("create");
    f.trust(&f.root);
    let repo = f.open(&project);
    let path = Path::new("package/file");
    assert_eq!(repo.file_history(path, 0, 10).unwrap()[0].path, path);
    assert_eq!(
        repo.folder_history(Path::new("package"), 0, 10).unwrap()[0].path,
        path
    );
}

#[test]
fn path_file_history_follows_a_rename_from_a_merged_side_branch() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "one\ntwo\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    f.git(&["switch", "-c", "side"]);
    f.git(&["mv", "old", "new"]);
    f.commit_at("side rename", 1_700_000_002);
    f.git(&["switch", "main"]);
    fs::write(f.root.join("unrelated"), "other work\n").unwrap();
    f.commit_at("main edit", 1_700_000_003);
    f.git(&["merge", "--no-ff", "-m", "merge", "side"]);
    let history = f
        .open(&f.root)
        .file_history(Path::new("new"), 0, 10)
        .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].change, PathChange::Renamed);
    assert_eq!(history[0].commit.subject, "side rename");
    assert_eq!(history[0].previous_path.as_deref(), Some(Path::new("old")));
    assert_eq!(history[1].commit.subject, "base");
    assert_eq!(history[1].path, Path::new("old"));
    let repo = f.open(&f.root);
    assert_eq!(
        repo.file_history(Path::new("new"), 0, 1).unwrap(),
        history[..1]
    );
    assert_eq!(
        repo.file_history(Path::new("new"), 1, 1).unwrap(),
        history[1..]
    );
}

#[test]
fn range_history_reports_only_commits_touching_the_range_and_pages() {
    let f = Fixture::new();
    let path = Path::new("file");
    for (index, (message, text)) in [
        ("create", "header\noriginal\nfooter\n"),
        ("header", "new header\noriginal\nfooter\n"),
        ("selection", "new header\nchanged\nfooter\n"),
        ("footer", "new header\nchanged\nnew footer\n"),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(f.root.join(path), text).unwrap();
        f.commit_at(message, 1_700_000_000 + index as i64);
    }
    let repo = f.open(&f.root);
    let result = repo.range_history(path, 2, 2, 0, 10).unwrap();
    assert!(!result.uncommitted);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["selection", "create"]
    );
    let hunk = &result.entries[0].hunks[0];
    assert_eq!((hunk.old_start, hunk.new_start), (2, 2));
    assert_eq!(hunk.lines[0].content, b"original\n");
    assert_eq!(hunk.lines[1].content, b"changed\n");
    assert_eq!(
        repo.range_history(path, 2, 2, 1, 1).unwrap().entries,
        result.entries[1..]
    );
}

#[test]
fn range_history_follows_renames_and_preserves_colons_in_paths() {
    let f = Fixture::new();
    fs::write(f.root.join("old:file"), "header\noriginal\nfooter\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    f.git(&["mv", "old:file", "new:file"]);
    f.commit_at("rename", 1_700_000_002);
    fs::write(f.root.join("new:file"), "header\nchanged\nfooter\n").unwrap();
    f.commit_at("edit", 1_700_000_003);
    let result = f
        .open(&f.root)
        .range_history(Path::new("new:file"), 2, 2, 0, 10)
        .unwrap();
    assert_eq!(result.entries.len(), 2);
    assert_eq!(result.entries[0].path, Path::new("new:file"));
    assert_eq!(result.entries[1].path, Path::new("old:file"));
}

#[test]
fn range_history_maps_working_lines_through_insertions_and_replacements() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "header\noriginal\nfooter\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    fs::write(f.root.join(path), "header\nchanged\nfooter\n").unwrap();
    f.commit_at("edit", 1_700_000_002);
    fs::write(f.root.join(path), "inserted\nheader\nchanged\nnew footer\n").unwrap();
    let repo = f.open(&f.root);
    let mapped = repo.range_history(path, 3, 3, 0, 10).unwrap();
    assert!(!mapped.uncommitted);
    assert_eq!(mapped.entries[0].commit.subject, "edit");
    assert_eq!(mapped.entries[0].hunks[0].new_start, 2);
    let mixed = repo.range_history(path, 3, 4, 0, 10).unwrap();
    assert!(mixed.uncommitted);
    assert_eq!(mixed.entries, mapped.entries);
    for (path, line) in [
        (path, 1),
        (Path::new("untracked"), 1),
        (Path::new("new-index"), 1),
    ] {
        if path != Path::new("file") {
            fs::write(f.root.join(path), "new line\n").unwrap();
        }
        if path == Path::new("new-index") {
            f.git(&["add", "new-index"]);
        }
        let new = repo.range_history(path, line, line, 0, 10).unwrap();
        assert!(new.uncommitted);
        assert!(new.entries.is_empty());
    }
}

#[test]
fn range_history_disables_configured_diff_drivers() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(".gitattributes"), "file diff=probe\n").unwrap();
    fs::write(f.root.join(path), "one\ntwo\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    let mut raw = f.git(&["cat-file", "commit", "HEAD"]);
    let header_end = raw.windows(2).position(|pair| pair == b"\n\n").unwrap();
    raw.splice(
        header_end..header_end,
        b"\ngpgsig -----BEGIN PGP SIGNATURE-----\n test signature\n -----END PGP SIGNATURE-----"
            .iter()
            .copied(),
    );
    fs::write(f.root.join(".git/raw-commit"), raw).unwrap();
    let oid = f.git(&["hash-object", "-w", "-t", "commit", ".git/raw-commit"]);
    f.git(&[
        "update-ref",
        "refs/heads/main",
        std::str::from_utf8(&oid).unwrap().trim(),
    ]);
    f.hook("gpg-probe", "printf invoked > .git/gpg-ran; exit 1");
    f.hook(
        "diff-probe",
        "printf invoked > .git/diff-ran; printf 'converted\\n'",
    );
    f.git(&["config", "diff.probe.command", ".git/hooks/diff-probe"]);
    f.git(&["config", "diff.probe.textconv", ".git/hooks/diff-probe"]);
    f.git(&["config", "gpg.program", ".git/hooks/gpg-probe"]);
    f.git(&["config", "log.showSignature", "true"]);
    f.git(&["config", "log.follow", "true"]);
    fs::write(f.root.join(path), "one\ntwo\nworking\n").unwrap();
    let result = f.open(&f.root).range_history(path, 2, 2, 0, 10).unwrap();
    assert_eq!(result.entries[0].hunks[0].lines[0].content, b"two\n");
    assert!(!result.uncommitted);
    assert!(!f.root.join(".git/diff-ran").exists());
    assert!(!f.root.join(".git/gpg-ran").exists());
}

#[test]
fn range_history_rejects_invalid_ranges_without_spawning_git() {
    let f = Fixture::new();
    let repo = f.open(&f.root);
    fs::remove_file(&f.marker).unwrap();
    for (start, end) in [(0, 1), (3, 2)] {
        assert!(matches!(
            repo.range_history(Path::new("file"), start, end, 0, 10),
            Err(GitError::Failed { .. })
        ));
    }
    assert!(!f.marker.exists());
}

#[test]
fn range_history_maps_working_lines_past_a_deleted_block() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "one\ntwo\nthree\nfour\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    fs::write(f.root.join(path), "one\ntwo\nthree\nFOUR\n").unwrap();
    f.commit_at("edit four", 1_700_000_002);
    fs::write(f.root.join(path), "three\nFOUR\n").unwrap();
    let repo = f.open(&f.root);
    let history = repo.range_history(path, 2, 2, 0, 10).unwrap();
    assert!(!history.uncommitted);
    assert_eq!(
        history
            .entries
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["edit four", "create"]
    );
    assert_eq!(history.entries[0].hunks[0].new_start, 4);
    let first = repo.range_history(path, 1, 1, 0, 10).unwrap();
    assert_eq!(
        first
            .entries
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["create"]
    );
}

fn merge_resolution() -> Fixture {
    let f = Fixture::new();
    fs::create_dir(f.root.join("folder")).unwrap();
    let file = f.root.join("folder/file");
    fs::write(&file, "base\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    f.git(&["switch", "-c", "side"]);
    fs::write(&file, "side\n").unwrap();
    f.commit_at("side", 1_700_000_002);
    f.git(&["switch", "main"]);
    fs::write(&file, "main\n").unwrap();
    f.commit_at("main", 1_700_000_003);
    assert!(!f.git_output(&["merge", "side"]).status.success());
    fs::write(&file, "resolution\n").unwrap();
    f.commit_at("merge resolution", 1_700_000_004);
    fs::write(&file, "tip\n").unwrap();
    f.commit_at("tip", 1_700_000_005);
    f
}

#[test]
fn path_history_includes_merge_resolution_and_pages_across_it() {
    let f = merge_resolution();
    let repo = f.open(&f.root);
    let path = Path::new("folder/file");
    let folder = Path::new("folder");
    for history in [
        repo.file_history(path, 0, 10).unwrap(),
        repo.folder_history(folder, 0, 10).unwrap(),
    ] {
        assert_eq!(history[0].commit.subject, "tip");
        assert_eq!(history[1].commit.subject, "merge resolution");
        assert_eq!(history[1].change, PathChange::Modified);
        assert_eq!(history[1].path, path);
    }
    let all = repo.file_history(path, 0, 10).unwrap();
    let folders = repo.folder_history(folder, 0, 10).unwrap();
    for skip in 0..all.len() {
        assert_eq!(repo.file_history(path, skip, 1).unwrap(), all[skip..=skip]);
    }
    for skip in 0..folders.len() {
        assert_eq!(
            repo.folder_history(folder, skip, 1).unwrap(),
            folders[skip..=skip]
        );
    }
}

#[test]
fn range_history_pages_across_a_merge_without_a_patch() {
    let f = merge_resolution();
    let path = Path::new("folder/file");
    let repo = f.open(&f.root);
    let all = repo.range_history(path, 1, 1, 0, 10).unwrap().entries;
    assert_eq!(all[0].commit.subject, "tip");
    assert_eq!(all[1].commit.subject, "merge resolution");
    assert_eq!(all[1].path, path);
    for skip in 0..all.len() {
        assert_eq!(
            repo.range_history(path, 1, 1, skip, 1).unwrap().entries,
            all[skip..=skip]
        );
    }
}

#[test]
fn range_history_excludes_edits_of_a_deleted_line_between_selected_lines() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "one\ntwo\nthree\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    fs::write(f.root.join(path), "one\nTWO\nthree\n").unwrap();
    f.commit_at("edit deleted line", 1_700_000_002);
    fs::write(f.root.join(path), "one\nTWO\nTHREE\n").unwrap();
    f.commit_at("edit retained line", 1_700_000_003);
    fs::write(f.root.join(path), "one\nTHREE\n").unwrap();

    let history = f.open(&f.root).range_history(path, 1, 2, 0, 10).unwrap();
    assert!(!history.uncommitted);
    let subjects = history
        .entries
        .iter()
        .map(|entry| entry.commit.subject.as_str())
        .collect::<Vec<_>>();
    assert_eq!(subjects, ["edit retained line", "create"]);
    assert_eq!(history.entries[0].hunks[0].new_start, 3);
}

#[test]
fn range_history_contents_maps_a_selection_below_unsaved_inserted_lines() {
    let f = Fixture::new();
    let path = Path::new("file");
    f.commit_file("file", "header\nold line\nfooter\n", "create");
    let changed = f.commit_file("file", "header\nchanged line\nfooter\n", "edit line");
    let repo = f.open(&f.root);
    let history = repo
        .range_history_contents(
            path,
            b"unsaved\nheader\nchanged line\nfooter\n",
            3,
            3,
            0,
            10,
            &Cancel::new(),
        )
        .unwrap();
    assert!(!history.uncommitted);
    assert_eq!(history.entries.len(), 2);
    assert_eq!(history.entries[0].commit.oid, changed);
    assert_eq!(history.entries[0].hunks[0].new_start, 2);
}

#[test]
fn range_history_contents_flags_lines_that_exist_only_in_the_buffer() {
    let f = Fixture::new();
    let path = Path::new("file");
    f.commit_file("file", "header\noriginal\nfooter\n", "create");
    let repo = f.open(&f.root);
    let buffer = b"header\nreplacement\nfooter\ninserted\n";
    let cancel = Cancel::new();
    for line in [2, 4] {
        let history = repo
            .range_history_contents(path, buffer, line, line, 0, 10, &cancel)
            .unwrap();
        assert!(history.uncommitted);
        assert!(history.entries.is_empty());
    }
    let history = repo
        .range_history_contents(path, buffer, 2, 4, 0, 10, &cancel)
        .unwrap();
    assert!(history.uncommitted);
    assert_eq!(history.entries.len(), 1);
    assert_eq!(history.entries[0].hunks[0].new_start, 3);
}

#[test]
fn range_history_contents_with_the_head_text_equals_range_history() {
    let f = Fixture::new();
    let path = Path::new("file");
    f.commit_file("file", "header\nbefore\nfooter\n", "create");
    let contents = "header\nafter\nfooter\n";
    f.commit_file("file", contents, "edit");
    let repo = f.open(&f.root);
    let cancel = Cancel::new();
    for skip in 0..3 {
        assert_eq!(
            repo.range_history_contents(path, contents.as_bytes(), 2, 2, skip, 1, &cancel)
                .unwrap(),
            repo.range_history(path, 2, 2, skip, 1).unwrap()
        );
    }
}

#[test]
fn range_history_contents_ignores_line_ending_only_differences() {
    let f = Fixture::new();
    let path = Path::new("file");
    f.commit_file("file", "first\r\nsecond\r\nthird\n", "mixed endings");
    let repo = f.open(&f.root);
    assert_eq!(
        repo.range_history_contents(
            path,
            b"first\nsecond\r\nthird\r\n",
            1,
            3,
            0,
            10,
            &Cancel::new()
        )
        .unwrap(),
        repo.range_history(path, 1, 3, 0, 10).unwrap()
    );
}

#[test]
fn range_history_contents_for_a_file_absent_from_head_is_all_uncommitted() {
    let f = Fixture::new();
    f.commit_file("other", "base\n", "base");
    let path = Path::new("new");
    let repo = f.open(&f.root);
    let history = repo
        .range_history_contents(path, b"new\n", 1, 1, 0, 10, &Cancel::new())
        .unwrap();
    assert!(history.uncommitted);
    assert!(history.entries.is_empty());
}

#[test]
fn a_cancelled_file_history_returns_interruption() {
    let f = Fixture::new();
    let path = Path::new("file");
    f.commit_file("file", "base\n", "base");
    let repo = f.open(&f.root);
    let cancel = Cancel::new();
    cancel.cancel();
    fs::remove_file(&f.marker).unwrap();
    for result in [
        repo.file_history_cancellable(path, 0, 10, &cancel),
        repo.folder_history_cancellable(Path::new(""), 0, 10, &cancel),
    ] {
        assert!(
            matches!(result, Err(GitError::Process(ProcessError::Io(ref error))) if error.kind() == ErrorKind::Interrupted),
            "{result:?}"
        );
    }
    assert!(!f.marker.exists());
}
