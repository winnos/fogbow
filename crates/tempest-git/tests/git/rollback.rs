use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use tempest_git::{GitError, RollbackAction, RollbackError, RollbackOptions};
use tempest_history::{HistoryStore, Retention};

use crate::support::Fixture;

#[test]
fn restores_modified_files_and_proves_both_mm_versions() {
    for (index, worktree) in [
        ("base", "working"),
        ("staged", "staged"),
        ("staged", "working"),
    ] {
        let fixture = Fixture::new();
        fixture.commit_file("file", "base", "base");
        let path = fixture.root.join("file");
        fs::write(&path, index).unwrap();
        fixture.git(&["add", "file"]);
        fs::write(&path, worktree).unwrap();
        let repo = fixture.open(&fixture.root);
        let history = history(&fixture);
        let rolled = &repo
            .rollback(&history, &[Path::new("file")], RollbackOptions::default())
            .unwrap()[0];
        assert_eq!(rolled.action, RollbackAction::Restored);
        assert_eq!(fs::read(&path).unwrap(), b"base");
        assert_eq!(fixture.git(&["show", ":file"]), b"base");
        let saved = rolled.snapshot.unwrap();
        assert_eq!(
            history.content(&path, saved.id).unwrap(),
            worktree.as_bytes()
        );
        let revisions = history.revisions(&path).unwrap();
        assert_eq!(revisions[0], saved);
        if index == "staged" && worktree != index {
            let staged = rolled.index_snapshot.unwrap();
            assert_eq!(revisions, [saved, staged]);
            assert_eq!(history.content(&path, staged.id).unwrap(), b"staged");
        } else {
            assert_eq!(rolled.index_snapshot, None);
            assert_eq!(revisions, [saved]);
        }
        history.restore(&path, saved.id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), worktree.as_bytes());
    }
}

#[test]
fn recreates_both_deleted_tracked_states_without_reading_history() {
    for staged in [false, true] {
        let fixture = Fixture::new();
        fixture.commit_file("file", "base", "base");
        let path = fixture.root.join("file");
        if staged {
            fixture.git(&["rm", "file"]);
        } else {
            fs::remove_file(&path).unwrap();
        }
        let repo = fixture.open(&fixture.root);
        let history = history(&fixture);
        let rolled = &repo
            .rollback(&history, &[Path::new("file")], RollbackOptions::default())
            .unwrap()[0];
        assert_eq!(rolled.action, RollbackAction::Recreated);
        assert_eq!(fs::read(&path).unwrap(), b"base");
        assert_eq!(fixture.git(&["show", ":file"]), b"base");
        assert_eq!(rolled.snapshot, None);
        assert_eq!(rolled.index_snapshot, None);
        assert!(history.revisions(&path).unwrap().is_empty());
    }
}

#[test]
fn recreates_md_and_retains_the_staged_blob() {
    let fixture = Fixture::new();
    fixture.commit_file("file", "base", "base");
    let path = fixture.root.join("file");
    fs::write(&path, b"staged").unwrap();
    fixture.git(&["add", "file"]);
    fs::remove_file(&path).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let rolled = &repo
        .rollback(&history, &[Path::new("file")], RollbackOptions::default())
        .unwrap()[0];
    assert_eq!(rolled.action, RollbackAction::Recreated);
    assert_eq!(fs::read(&path).unwrap(), b"base");
    assert_eq!(fixture.git(&["show", ":file"]), b"base");
    assert_eq!(rolled.snapshot, None);
    let staged = rolled.index_snapshot.unwrap();
    assert_eq!(history.content(&path, staged.id).unwrap(), b"staged");
    history.restore(&path, staged.id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"staged");
}

#[test]
fn skips_then_removes_untracked_file_and_preserves_its_directory() {
    let fixture = Fixture::new();
    fixture.commit_file("base", "base", "base");
    let name = Path::new("new/sub/file");
    let path = fixture.root.join(name);
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).unwrap();
    fs::write(&path, b"untracked").unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let skipped = &repo
        .rollback(&history, &[name], RollbackOptions::default())
        .unwrap()[0];
    assert_eq!(skipped.action, RollbackAction::Skipped);
    assert_eq!(fs::read(&path).unwrap(), b"untracked");
    assert!(history.revisions(&path).unwrap().is_empty());
    let deleted = &repo
        .rollback(
            &history,
            &[name],
            RollbackOptions {
                delete_untracked: true,
                ..RollbackOptions::default()
            },
        )
        .unwrap()[0];
    assert_eq!(deleted.action, RollbackAction::Deleted);
    assert!(!path.exists());
    assert!(parent.is_dir());
    history
        .restore(&path, deleted.snapshot.unwrap().id)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"untracked");
}

#[test]
fn unstages_then_removes_added_file_without_removing_its_directories() {
    let fixture = Fixture::new();
    fixture.commit_file("base", "base", "base");
    let name = Path::new("new/sub/file");
    let path = fixture.root.join(name);
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).unwrap();
    fs::write(&path, b"added").unwrap();
    fixture.git(&["add", "new/sub/file"]);
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let unstaged = &repo
        .rollback(&history, &[name], RollbackOptions::default())
        .unwrap()[0];
    assert_eq!(unstaged.action, RollbackAction::Unstaged);
    assert_eq!(fs::read(&path).unwrap(), b"added");
    assert!(fixture.git(&["ls-files", "--", "new/sub/file"]).is_empty());
    assert!(history.revisions(&path).unwrap().is_empty());

    fixture.git(&["add", "new/sub/file"]);
    let deleted = &repo.rollback(&history, &[name], delete_added()).unwrap()[0];
    assert_eq!(deleted.action, RollbackAction::Deleted);
    assert_eq!(deleted.index_snapshot, None);
    assert!(fixture.git(&["ls-files", "--", "new/sub/file"]).is_empty());
    assert!(!path.exists());
    assert!(parent.is_dir());
    history
        .restore(&path, deleted.snapshot.unwrap().id)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"added");
}

#[test]
fn drops_ad_only_after_proving_the_staged_blob() {
    let fixture = Fixture::new();
    fixture.commit_file("base", "base", "base");
    let path = fixture.root.join("file");
    fs::write(&path, b"staged").unwrap();
    fixture.git(&["add", "file"]);
    fs::remove_file(&path).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let rolled = &repo
        .rollback(&history, &[Path::new("file")], delete_added())
        .unwrap()[0];
    assert_eq!(rolled.action, RollbackAction::Deleted);
    assert_eq!(rolled.snapshot, None);
    assert!(!path.exists());
    assert!(fixture.git(&["ls-files", "--", "file"]).is_empty());
    let staged = rolled.index_snapshot.unwrap();
    assert_eq!(history.content(&path, staged.id).unwrap(), b"staged");
    history.restore(&path, staged.id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"staged");
}

#[test]
fn either_rename_path_selects_both_sides_and_obeys_delete_added() {
    for (selected, options, expected) in [
        ("old", RollbackOptions::default(), RollbackAction::Unstaged),
        ("new/sub/file", delete_added(), RollbackAction::Deleted),
    ] {
        let fixture = Fixture::new();
        fixture.commit_file("old", "base", "base");
        let new = fixture.root.join("new/sub/file");
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fixture.git(&["mv", "old", "new/sub/file"]);
        let repo = fixture.open(&fixture.root);
        let history = history(&fixture);
        let rolled = repo
            .rollback(&history, &[Path::new(selected)], options)
            .unwrap();
        assert_eq!(rolled.len(), 2);
        assert_eq!(rolled[0].path, Path::new("old"));
        assert_eq!(rolled[0].action, RollbackAction::Recreated);
        assert_eq!(rolled[1].path, Path::new("new/sub/file"));
        assert_eq!(rolled[1].action, expected);
        assert_eq!(fixture.git(&["show", ":old"]), b"base");
        assert!(fixture.git(&["ls-files", "--", "new/sub/file"]).is_empty());
        assert_eq!(fs::read(fixture.root.join("old")).unwrap(), b"base");
        if options.delete_added {
            assert!(!new.exists());
            assert!(new.parent().unwrap().is_dir());
            history
                .restore(&new, rolled[1].snapshot.unwrap().id)
                .unwrap();
        } else {
            assert!(history.revisions(&new).unwrap().is_empty());
        }
        assert_eq!(fs::read(new).unwrap(), b"base");
    }
}

#[test]
fn refuses_files_over_the_history_limit_before_any_mutation() {
    let fixture = Fixture::new();
    fixture.commit_file("first", "base", "base");
    fixture.commit_file("large", "base", "base");
    fs::write(fixture.root.join("first"), b"working").unwrap();
    let path = fixture.root.join("large");
    let large = vec![b'x'; 8 * 1024 * 1024 + 1];
    fs::write(&path, &large).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    assert!(matches!(
        repo.rollback(&history, &[Path::new("first"), Path::new("large")], RollbackOptions::default()),
        Err(RollbackError::NotSnapshotted { path }) if path == Path::new("large")
    ));
    assert_eq!(fs::read(path).unwrap(), large);
    assert_eq!(fs::read(fixture.root.join("first")).unwrap(), b"working");
}

#[test]
fn refuses_oversized_staged_bytes_even_when_the_worktree_file_is_small() {
    let fixture = Fixture::new();
    fixture.commit_file("file", "base", "base");
    let path = fixture.root.join("file");
    let large = vec![b'x'; 8 * 1024 * 1024 + 1];
    fs::write(&path, &large).unwrap();
    fixture.git(&["add", "file"]);
    fs::write(&path, b"working").unwrap();
    let index = fixture.git(&["ls-files", "-s", "--", "file"]);
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    assert!(matches!(
        repo.rollback(&history, &[Path::new("file")], RollbackOptions::default()),
        Err(RollbackError::NotSnapshotted { path }) if path == Path::new("file")
    ));
    assert_eq!(fs::read(&path).unwrap(), b"working");
    assert_eq!(fixture.git(&["ls-files", "-s", "--", "file"]), index);
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn refuses_mode_only_changes_in_the_worktree_or_index() {
    let fixture = Fixture::new();
    fixture.git(&["config", "core.filemode", "true"]);
    fixture.commit_file("file", "base", "base");
    let name = Path::new("file");
    let path = fixture.root.join(name);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    for stage in [false, true] {
        if stage {
            fixture.git(&["add", "file"]);
        }
        let index = fixture.git(&["ls-files", "-s", "--", "file"]);
        assert!(matches!(
            repo.rollback(&history, &[name], RollbackOptions::default()),
            Err(RollbackError::Unsupported {
                reason: "mode-only change",
                ..
            })
        ));
        assert_ne!(fs::metadata(&path).unwrap().permissions().mode() & 0o100, 0);
        assert_eq!(fixture.git(&["ls-files", "-s", "--", "file"]), index);
    }
}

#[test]
fn reuses_an_identical_newest_revision() {
    let fixture = Fixture::new();
    fixture.commit_file("file", "base", "base");
    let path = fixture.root.join("file");
    fs::write(&path, b"working").unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let saved = history.record(&path, b"working").unwrap().unwrap();
    let rolled = &repo
        .rollback(&history, &[Path::new("file")], RollbackOptions::default())
        .unwrap()[0];
    assert_eq!(rolled.snapshot, Some(saved));
    assert_eq!(history.revisions(&path).unwrap(), [saved]);
    assert_eq!(fs::read(path).unwrap(), b"base");
}

#[test]
fn refuses_a_symlink_before_changing_another_path() {
    let fixture = Fixture::new();
    fixture.commit_file("file", "base", "base");
    let path = fixture.root.join("file");
    fs::write(&path, b"working").unwrap();
    symlink("file", fixture.root.join("link")).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    assert!(matches!(
        repo.rollback(&history, &[Path::new("file"), Path::new("link")], RollbackOptions {
            delete_untracked: true, ..RollbackOptions::default()
        }),
        Err(RollbackError::Unsupported { path, .. }) if path == Path::new("link")
    ));
    assert_eq!(fs::read(path).unwrap(), b"working");
    assert_eq!(
        fs::read_link(fixture.root.join("link")).unwrap(),
        Path::new("file")
    );
}

#[test]
fn refuses_conflicted_paths_and_an_unborn_head() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let path = Path::new("file");
    assert!(matches!(
        repo.rollback(&history, &[path], RollbackOptions::default()),
        Err(RollbackError::Unsupported { .. })
    ));

    fixture.commit_file("file", "base\n", "base");
    fixture.git(&["switch", "-c", "other"]);
    fixture.commit_file("file", "other\n", "other");
    fixture.git(&["switch", "main"]);
    fixture.commit_file("file", "main\n", "main");
    assert!(!fixture.git_output(&["merge", "other"]).status.success());
    let bytes = fs::read(fixture.root.join(path)).unwrap();
    assert!(matches!(
        repo.rollback(&history, &[path], RollbackOptions::default()),
        Err(RollbackError::Git(GitError::UnresolvedConflicts { paths })) if paths == [path]
    ));
    assert_eq!(fs::read(fixture.root.join(path)).unwrap(), bytes);
}

fn history(fixture: &Fixture) -> HistoryStore {
    HistoryStore::open(&fixture.settings, Retention::default()).unwrap()
}

fn delete_added() -> RollbackOptions {
    RollbackOptions {
        delete_added: true,
        ..RollbackOptions::default()
    }
}

#[test]
fn regression_unstaging_ad_preserves_index_bytes() {
    assert_staged_addition_is_preserved(None);
}

#[test]
fn regression_unstaging_am_preserves_index_bytes() {
    assert_staged_addition_is_preserved(Some(b"working"));
}

#[test]
fn regression_unstaging_keeps_a_worktree_file_above_the_history_limit() {
    assert_staged_addition_is_preserved(Some(&vec![b'x'; 8 * 1024 * 1024 + 1]));
}

fn assert_staged_addition_is_preserved(working: Option<&[u8]>) {
    let fixture = Fixture::new();
    fixture.commit_file("base", "base", "base");
    let path = fixture.root.join("file");
    fs::write(&path, b"staged").unwrap();
    fixture.git(&["add", "file"]);
    if let Some(bytes) = working {
        fs::write(&path, bytes).unwrap();
    } else {
        fs::remove_file(&path).unwrap();
    }

    let repo = fixture.open(&fixture.root);
    let history = history(&fixture);
    let rolled = &repo
        .rollback(&history, &[Path::new("file")], RollbackOptions::default())
        .unwrap()[0];
    assert_eq!(rolled.action, RollbackAction::Unstaged);
    assert!(fixture.git(&["ls-files", "--", "file"]).is_empty());
    assert_eq!(fs::read(&path).ok().as_deref(), working);
    let staged = rolled
        .index_snapshot
        .as_ref()
        .expect("staged addition is recoverable");
    assert_eq!(history.content(&path, staged.id).unwrap(), b"staged");
}
