use std::{fs, path::PathBuf};

use tempest_git::{Entry, GitError};
use tempest_history::{HistoryStore, Retention};

use crate::support::Fixture;

const PATH: &str = "folder/f";

fn merge(delete_theirs: bool) -> Fixture {
    let fixture = Fixture::new();
    let file = fixture.root.join(PATH);
    fs::create_dir(file.parent().unwrap()).unwrap();
    fixture.commit_file(PATH, "base\n", "base");
    fixture.git(&["switch", "-c", "other"]);
    if delete_theirs {
        fixture.git(&["rm", PATH]);
        fixture.commit_all("remove");
    } else {
        fixture.commit_file(PATH, "theirs\n", "theirs");
    }
    fixture.git(&["switch", "main"]);
    fixture.commit_file(PATH, "ours\n", "ours");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    fixture
}

fn entry(repo: &tempest_git::Repository) -> Entry {
    repo.status().unwrap().entries.into_iter().next().unwrap()
}

fn history(fixture: &Fixture) -> HistoryStore {
    HistoryStore::open(&fixture.settings, Retention::default()).unwrap()
}

#[test]
fn resolve_writes_the_bytes_and_stages_stage_zero() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    repo.resolve_conflict(&entry(&repo), &history(&fixture), &before, b"resolved\n")
        .unwrap();
    assert_eq!(fs::read(file).unwrap(), b"resolved\n");
    assert_eq!(fixture.git(&["show", ":folder/f"]), b"resolved\n");
    assert!(fixture.git(&["ls-files", "-u", "--", PATH]).is_empty());
}

#[test]
fn resolve_is_refused_after_the_merge_was_aborted_and_leaves_the_file() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    fixture.git(&["merge", "--abort"]);
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolved\n"),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fs::read(file).unwrap(), b"ours\n");
}

#[test]
fn resolve_is_refused_when_the_stages_changed() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    fixture.git(&["merge", "--abort"]);
    fixture.git(&["switch", "other"]);
    fixture.commit_file(PATH, "different theirs\n", "change the third stage");
    fixture.git(&["switch", "main"]);
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    assert!(matches!(entry(&repo), Entry::Conflicted { .. }));
    assert_ne!(entry(&repo), conflict);
    fs::write(&file, &before).unwrap();
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolved\n"),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fs::read(file).unwrap(), before);
}

#[test]
fn a_tracked_entry_is_not_accepted() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    fixture.git(&["add", "--", PATH]);
    let tracked = entry(&repo);
    assert!(matches!(tracked, Entry::Tracked { .. }));
    assert!(repo.conflict_sides(&tracked).is_err());
    assert!(matches!(
        repo.resolve_conflict(&tracked, &history(&fixture), &before, b"resolved\n"),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fs::read(file).unwrap(), before);
}

#[test]
fn sides_return_base_ours_and_theirs() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let sides = repo.conflict_sides(&entry(&repo)).unwrap();
    assert_eq!(sides.base.as_deref(), Some(b"base\n".as_slice()));
    assert_eq!(sides.ours.as_deref(), Some(b"ours\n".as_slice()));
    assert_eq!(sides.theirs.as_deref(), Some(b"theirs\n".as_slice()));
}

#[test]
fn a_deleted_side_is_none() {
    let fixture = merge(true);
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.conflict_sides(&entry(&repo)).unwrap().theirs, None);
}

#[cfg(unix)]
#[test]
fn the_executable_bit_survives_the_write() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(PATH);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    let before = fs::read(&file).unwrap();
    repo.resolve_conflict(&entry(&repo), &history(&fixture), &before, b"resolved\n")
        .unwrap();
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(
        fixture
            .git(&["ls-files", "-s", "--", PATH])
            .starts_with(b"100755 ")
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_parent_outside_the_worktree_is_refused() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let outside = tempfile::tempdir().unwrap();
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    let parent = file.parent().unwrap();
    fs::remove_file(&file).unwrap();
    fs::remove_dir(parent).unwrap();
    fs::write(outside.path().join("f"), &before).unwrap();
    std::os::unix::fs::symlink(outside.path(), parent).unwrap();
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolved\n"),
        Err(GitError::OutsideProject)
    ));
    assert_eq!(fs::read(outside.path().join("f")).unwrap(), before);
}

#[test]
fn resolve_snapshots_the_worktree_file() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(PATH);
    let before = b"hand-edited result\n";
    fs::write(&file, before).unwrap();
    let history = history(&fixture);
    repo.resolve_conflict(&entry(&repo), &history, before, b"new result\n")
        .unwrap();
    let revisions = history.revisions(&file).unwrap();
    assert_eq!(history.content(&file, revisions[0].id).unwrap(), before);
}

#[test]
fn resolve_is_refused_when_the_worktree_bytes_changed() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(PathBuf::from(PATH));
    let conflict = entry(&repo);
    let before = fs::read(&file).unwrap();
    fs::write(&file, b"outside edit\n").unwrap();
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolved\n"),
        Err(GitError::StalePatch)
    ));
    assert_eq!(fs::read(file).unwrap(), b"outside edit\n");
    assert_eq!(entry(&repo), conflict);
}

#[test]
fn a_locked_index_is_refused_before_the_worktree_write() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    let lock = fixture.root.join(".git/index.lock");
    fs::File::create(&lock).unwrap();
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolution\n"),
        Err(GitError::Locked { path }) if path == lock
    ));
    assert_eq!(fs::read(file).unwrap(), before);
    assert_eq!(entry(&repo), conflict);
}

#[test]
fn a_stage_failure_after_the_write_restores_the_conflicted_file() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    let git_dir = fixture.root.join(".git");
    let arm = git_dir.join("test-late-lock");
    let lock = git_dir.join("index.lock");
    fs::File::create(&arm).unwrap();
    let launcher = fixture.root.with_file_name("bin").join("git.body");
    let original = fs::read_to_string(launcher).unwrap();
    fixture.script(
        "git",
        &format!(
            "for arg do\n    if [ \"$arg\" = add ] && [ -f .git/test-late-lock ]; then\n        rm .git/test-late-lock\n        : > .git/index.lock\n    fi\ndone\n{original}"
        ),
    );

    let history = history(&fixture);
    let resolution = b"resolution\n";
    assert!(
        repo.resolve_conflict(&conflict, &history, &before, resolution)
            .is_err()
    );
    assert!(lock.is_file());
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(entry(&repo), conflict);

    fs::remove_file(lock).unwrap();
    repo.resolve_conflict(&conflict, &history, &before, resolution)
        .unwrap();
    assert_eq!(fs::read(file).unwrap(), resolution);
    assert!(fixture.git(&["ls-files", "-u", "--", PATH]).is_empty());
}

fn fail_stage_after(fixture: &Fixture, command: &str) {
    let launcher = fixture.root.with_file_name("bin").join("git.body");
    let original = fs::read_to_string(launcher).unwrap();
    fixture.script(
        "git",
        &format!(
            r#"for arg do
    if [ "$arg" = add ]; then
        {command} || exit 2
        : > .git/index.lock
        break
    fi
done
{original}"#
        ),
    );
}

#[test]
fn a_stage_failure_keeps_a_newer_worktree_edit() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = fs::read(&file).unwrap();
    fail_stage_after(&fixture, "printf 'external edit' > folder/f");

    assert!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolution")
            .is_err()
    );
    assert!(fixture.root.join(".git/index.lock").is_file());
    assert_eq!(fs::read_to_string(file).unwrap(), "external edit");
}

#[cfg(unix)]
#[test]
fn a_stage_failure_keeps_the_file_beyond_a_new_parent_symlink() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let before = fs::read(fixture.root.join(PATH)).unwrap();
    let outside = fixture.root.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    // Matching bytes make the path check necessary even with a content check.
    let resolution = "resolution";
    fs::write(outside.join("f"), resolution).unwrap();
    fail_stage_after(&fixture, "mv folder ../moved && ln -s ../outside folder");

    assert!(
        repo.resolve_conflict(
            &conflict,
            &history(&fixture),
            &before,
            resolution.as_bytes()
        )
        .is_err()
    );
    assert!(fixture.root.join(".git/index.lock").is_file());
    assert_eq!(fs::read_to_string(outside.join("f")).unwrap(), resolution);
}

#[test]
fn resolve_is_refused_if_the_old_bytes_cannot_be_snapshotted() {
    let fixture = merge(false);
    let repo = fixture.open(&fixture.root);
    let conflict = entry(&repo);
    let file = fixture.root.join(PATH);
    let before = vec![b'a'; 8 * 1024 * 1024 + 1];
    fs::write(&file, &before).unwrap();
    assert!(matches!(
        repo.resolve_conflict(&conflict, &history(&fixture), &before, b"resolution\n"),
        Err(GitError::ConflictNotSnapshotted)
    ));
    assert_eq!(fs::read(file).unwrap(), before);
    assert_eq!(entry(&repo), conflict);
}
