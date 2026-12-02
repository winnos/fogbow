use std::{
    fs,
    path::{Path, PathBuf},
};

use tempest_git::{
    ApplyOutcome, Cancel, GitError, PathChange, Repository, Stash, StashSaveOptions,
};

use crate::support::Fixture;

fn repository() -> (Fixture, Repository) {
    let f = Fixture::new();
    fs::write(f.root.join("file"), "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    (f, repo)
}

fn save(f: &Fixture, repo: &Repository, value: &str) -> Stash {
    fs::write(f.root.join("file"), value).unwrap();
    repo.stash_save(value, false).unwrap().unwrap()
}

#[test]
fn stash_save_list_and_apply_round_trip() {
    let (f, repo) = repository();
    assert!(repo.stash_list().unwrap().is_empty());
    let base = repo.status().unwrap().head.oid.unwrap();
    let stash = save(&f, &repo, "stash message: with a colon");
    assert_eq!(stash.branch.as_deref(), Some("main"));
    assert_eq!(stash.message, "stash message: with a colon");
    assert_eq!(stash.index, 0);
    assert_eq!(stash.base, base);
    assert!(stash.time > 0);
    assert!(!stash.has_untracked);
    assert_eq!(repo.stash_list().unwrap(), [stash.clone()]);
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"base\n");
    assert_eq!(repo.stash_apply(&stash.oid).unwrap(), ApplyOutcome::Clean);
    assert_eq!(
        fs::read_to_string(f.root.join("file")).unwrap(),
        stash.message
    );
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_clean_save_is_empty_and_an_empty_message_uses_git_wip() {
    let (f, repo) = repository();
    assert_eq!(repo.stash_save("clean", true).unwrap(), None);
    fs::write(f.root.join("file"), "edit").unwrap();
    let stash = repo.stash_save("", false).unwrap().unwrap();
    assert_eq!(stash.branch.as_deref(), Some("main"));
    assert!(stash.message.ends_with(" base"));
    assert_eq!(repo.stash_save("clean again", false).unwrap(), None);
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_include_untracked_keeps_ignored_files_in_the_same_directory() {
    let (f, repo) = repository();
    fs::write(f.root.join(".gitignore"), "*.ignored\n").unwrap();
    f.commit_all("ignore");
    let directory = f.root.join("scratch");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("draft"), "draft").unwrap();
    fs::write(directory.join("keep.ignored"), "keep").unwrap();
    let stash = repo.stash_save("draft", true).unwrap().unwrap();
    assert!(stash.has_untracked);
    assert!(!directory.join("draft").exists());
    assert_eq!(fs::read(directory.join("keep.ignored")).unwrap(), b"keep");
    assert_eq!(repo.stash_apply(&stash.oid).unwrap(), ApplyOutcome::Clean);
    assert_eq!(fs::read(directory.join("draft")).unwrap(), b"draft");
    assert_eq!(fs::read(directory.join("keep.ignored")).unwrap(), b"keep");
}

#[test]
fn stash_is_repository_wide_from_an_opened_subfolder() {
    let (f, _) = repository();
    let package = f.root.join("package");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("package.json"), "{}\n").unwrap();
    f.commit_all("add the project manifest");
    let repo = f.open(&package);
    let outside = f.root.join("untracked-outside");
    fs::write(&outside, "outside").unwrap();
    let stash = repo.stash_save("repository-wide", true).unwrap().unwrap();
    assert!(!outside.exists());
    assert_eq!(repo.stash_apply(&stash.oid).unwrap(), ApplyOutcome::Clean);
    assert_eq!(fs::read(outside).unwrap(), b"outside");
}

#[test]
fn stash_apply_uses_the_commit_id_after_new_entries_shift_the_stack() {
    let (f, repo) = repository();
    save(&f, &repo, "first");
    let target = save(&f, &repo, "second");
    save(&f, &repo, "third");
    assert_eq!(repo.stash_list().unwrap()[1].oid, target.oid);
    assert_eq!(repo.stash_apply(&target.oid).unwrap(), ApplyOutcome::Clean);
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"second");
    assert_eq!(repo.stash_list().unwrap().len(), 3);
}

#[test]
fn stash_apply_reports_and_keeps_a_conflict_outside_the_opened_folder() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "stashed");
    let package = f.root.join("package");
    fs::create_dir(&package).unwrap();
    fs::write(f.root.join("file"), "committed difference\n").unwrap();
    f.commit_all("other");
    let subfolder = f.open(&package);
    assert_eq!(
        subfolder.stash_apply(&stash.oid).unwrap(),
        ApplyOutcome::Conflicted(vec![PathBuf::from("file")])
    );
    assert_eq!(subfolder.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_apply_returns_git_stderr_for_dirty_overlapping_changes() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "stashed");
    fs::write(f.root.join("file"), "dirty\n").unwrap();
    let error = repo.stash_apply(&stash.oid).unwrap_err();
    assert!(
        matches!(error, GitError::Failed { code: Some(_), stderr } if stderr.contains("overwritten"))
    );
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"dirty\n");
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_apply_rejects_an_object_that_is_not_a_stash() {
    let (f, repo) = repository();
    let head = repo.status().unwrap().head.oid.unwrap();
    for invalid in [head.as_str(), "--index"] {
        assert!(matches!(
            repo.stash_apply(invalid),
            Err(GitError::Failed { code: None, .. })
        ));
    }
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"base\n");
}

#[test]
fn stash_saved_on_detached_head_has_no_branch() {
    let (f, repo) = repository();
    f.git(&["switch", "--detach"]);
    let stash = save(&f, &repo, "detached");
    assert_eq!(stash.branch, None);
    assert_eq!(stash.message, "detached");
}

#[test]
fn stash_drop_removes_the_requested_middle_entry_after_another_push() {
    let (f, repo) = repository();
    let first = save(&f, &repo, "first");
    let second = save(&f, &repo, "second");
    let third = save(&f, &repo, "third");
    assert_eq!(second.index, 0);
    assert_eq!(repo.stash_list().unwrap()[1].oid, second.oid);
    repo.stash_drop(&second.oid).unwrap();
    assert_eq!(
        repo.stash_list().unwrap(),
        [third, Stash { index: 1, ..first }]
    );
    assert!(matches!(
        repo.stash_drop(&second.oid),
        Err(GitError::StaleStash {
            restored: false,
            dropped: None
        })
    ));
}

#[test]
fn stash_pop_restores_contents_and_removes_the_entry() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "pop");
    let result = repo.stash_pop(&stash.oid).unwrap();
    assert_eq!(result.apply, ApplyOutcome::Clean);
    assert!(result.dropped);
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"pop");
    assert!(repo.stash_list().unwrap().is_empty());
}

#[test]
fn stash_pop_keeps_the_entry_when_the_apply_conflicts() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "stashed");
    fs::write(f.root.join("file"), "committed difference\n").unwrap();
    f.commit_all("other");
    let result = repo.stash_pop(&stash.oid).unwrap();
    assert_eq!(
        result.apply,
        ApplyOutcome::Conflicted(vec![PathBuf::from("file")])
    );
    assert!(!result.dropped);
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_pop_restores_untracked_files_and_drops_the_entry() {
    let (f, repo) = repository();
    fs::write(f.root.join("file"), "tracked edit\n").unwrap();
    fs::write(f.root.join("new"), "untracked\n").unwrap();
    let stash = repo.stash_save("with untracked", true).unwrap().unwrap();
    assert!(stash.has_untracked);
    assert!(!f.root.join("new").exists());
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"base\n");
    let result = repo.stash_pop(&stash.oid).unwrap();
    assert_eq!(result.apply, ApplyOutcome::Clean);
    assert!(result.dropped);
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"untracked\n");
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"tracked edit\n");
    assert!(repo.stash_list().unwrap().is_empty());
}

#[test]
fn stash_without_untracked_leaves_new_files_and_saves_nothing_for_them_alone() {
    let (f, repo) = repository();
    fs::write(f.root.join("new"), "untracked\n").unwrap();
    assert_eq!(repo.stash_save("tracked only", false).unwrap(), None);
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"untracked\n");
    assert!(repo.stash_list().unwrap().is_empty());
    let stash = repo.stash_save("untracked only", true).unwrap().unwrap();
    assert!(stash.has_untracked);
    assert!(!f.root.join("new").exists());
}

#[test]
fn stash_apply_of_untracked_files_refuses_to_overwrite_and_keeps_the_entry() {
    let (f, repo) = repository();
    fs::write(f.root.join("new"), "stashed\n").unwrap();
    let stash = repo.stash_save("untracked", true).unwrap().unwrap();
    fs::write(f.root.join("new"), "recreated\n").unwrap();
    assert!(matches!(
        repo.stash_apply(&stash.oid),
        Err(GitError::Failed { code: Some(_), .. })
    ));
    assert!(repo.stash_pop(&stash.oid).is_err());
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"recreated\n");
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn stash_pop_of_an_entry_dropped_elsewhere_changes_nothing() {
    let (f, repo) = repository();
    let kept = save(&f, &repo, "kept");
    let gone = save(&f, &repo, "gone");
    f.git(&["stash", "drop", "stash@{0}"]);
    fs::write(f.root.join("file"), "dirty\n").unwrap();
    assert!(repo.stash_pop(&gone.oid).is_err());
    assert!(matches!(
        repo.stash_drop(&gone.oid),
        Err(GitError::StaleStash {
            restored: false,
            dropped: None
        })
    ));
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"dirty\n");
    assert_eq!(repo.stash_list().unwrap(), [kept]);
}

#[test]
fn stash_pop_keeps_the_entry_when_dirty_changes_block_the_apply() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "stashed");
    fs::write(f.root.join("file"), "dirty\n").unwrap();
    assert!(matches!(
        repo.stash_pop(&stash.oid),
        Err(GitError::Failed { code: Some(_), .. })
    ));
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"dirty\n");
    assert_eq!(repo.stash_list().unwrap(), [stash]);
}

#[test]
fn push_with_keep_index_leaves_the_staged_change_in_the_index() {
    let (f, repo) = repository();
    let file = f.root.join("file");
    fs::write(&file, "staged\n").unwrap();
    repo.stage(&[Path::new("file")]).unwrap();
    fs::write(&file, "unstaged\n").unwrap();
    let stash = repo
        .stash_push(
            "keep staged",
            StashSaveOptions {
                keep_index: true,
                include_untracked: false,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(f.git(&["show", ":file"]), b"staged\n");
    assert_eq!(fs::read(file).unwrap(), b"staged\n");
    assert_eq!(
        repo.read_commit_blob(&stash.oid, Path::new("file"))
            .unwrap()
            .as_deref(),
        Some(&b"unstaged\n"[..])
    );
}

#[test]
fn changes_list_tracked_files_against_the_base() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "first");
    save(&f, &repo, "second");
    f.commit_file("file", "later HEAD\n", "later");

    let changes = repo.stash_changes(&stash.oid, &Cancel::new()).unwrap();
    let [change] = changes.as_slice() else {
        panic!("expected one tracked change: {changes:?}");
    };
    assert_eq!(change.path, Path::new("file"));
    assert_eq!(change.previous_path, None);
    assert_eq!(change.change, PathChange::Modified);
    assert_eq!(change.left.as_deref(), Some(stash.base.as_str()));
    assert_eq!(change.right, stash.oid);
}

#[test]
fn changes_include_untracked_files_from_the_third_parent() {
    let (f, repo) = repository();
    let path = Path::new("drafts/new\tfile");
    fs::create_dir(f.root.join("drafts")).unwrap();
    fs::write(f.root.join(path), b"untracked\n").unwrap();
    fs::write(f.root.join("file"), b"tracked\n").unwrap();
    let stash = repo
        .stash_push(
            "both kinds",
            StashSaveOptions {
                include_untracked: true,
                keep_index: false,
            },
        )
        .unwrap()
        .unwrap();
    assert!(stash.has_untracked);

    let changes = repo.stash_changes(&stash.oid, &Cancel::new()).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].path, Path::new("file"));
    assert_eq!(changes[0].right, stash.oid);
    let change = &changes[1];
    assert_eq!(change.path, path);
    assert_eq!(change.change, PathChange::Added);
    assert_eq!(change.left, None);
    assert_eq!(change.right, f.git_text(&["rev-parse", "stash@{0}^3"]));
    assert_eq!(
        repo.read_commit_blob(&change.right, path)
            .unwrap()
            .as_deref(),
        Some(&b"untracked\n"[..])
    );
}

#[test]
fn changes_reject_an_id_that_is_not_on_the_stack() {
    let (f, repo) = repository();
    let stash = save(&f, &repo, "drop");
    repo.stash_drop(&stash.oid).unwrap();
    assert!(
        f.git_output(&["cat-file", "-e", &stash.oid])
            .status
            .success()
    );
    for oid in [&stash.base, &stash.oid] {
        assert!(matches!(
            repo.stash_changes(oid, &Cancel::new()),
            Err(GitError::Failed { code: None, .. })
        ));
    }
}
