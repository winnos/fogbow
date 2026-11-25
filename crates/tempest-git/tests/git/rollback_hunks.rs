use std::{fs, os::unix::fs::symlink, path::Path};

use tempest_diff::FileDiff;
use tempest_git::{DiffTarget, GitError, Repository, RollbackAction, RollbackError};
use tempest_history::{HistoryStore, Retention};

use crate::support::{Fixture, SleepingHook};

const FILE: &str = "file";

#[test]
fn reverses_the_middle_of_three_hunks_and_recovers_all_three_from_history() {
    let (fixture, repo, history) = changed_file("\n", true);
    let before = contents(&[3, 18, 39], "\n", true);
    let path = fixture.root.join(FILE);
    let diff = file_diff(&repo);
    assert_eq!(diff.hunks.len(), 3);
    let revision = repo.rollback_hunks(&history, &diff, &[1]).unwrap();
    assert_eq!(revision.action, RollbackAction::HunksReverted);
    assert_eq!(revision.path, Path::new(FILE));
    assert_eq!(revision.index_snapshot, None);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        contents(&[3, 39], "\n", true)
    );
    assert_eq!(
        fixture.git(&["show", ":file"]),
        contents(&[], "\n", true).into_bytes()
    );
    let snapshot = revision.snapshot.unwrap();
    assert_eq!(
        history.content(&path, snapshot.id).unwrap(),
        before.as_bytes()
    );
    history.restore(&path, snapshot.id).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), before);
}

#[test]
fn reverses_the_middle_of_three_fully_staged_hunks_on_both_sides() {
    let (fixture, repo, history) = changed_file("\n", true);
    fixture.git(&["add", FILE]);
    let before = fixture.git(&["diff", "--cached", "--", FILE]);
    assert!(String::from_utf8(before).unwrap().contains("+changed 18"));
    let rolled = repo
        .rollback_hunks(&history, &file_diff(&repo), &[1])
        .unwrap();
    assert_eq!(rolled.action, RollbackAction::HunksReverted);
    let expected = contents(&[3, 39], "\n", true);
    assert_eq!(fixture.git(&["show", ":file"]), expected.as_bytes());
    assert_eq!(
        fs::read_to_string(fixture.root.join(FILE)).unwrap(),
        expected
    );
    let staged = String::from_utf8(fixture.git(&["diff", "--cached", "--", FILE])).unwrap();
    assert_eq!(
        staged
            .lines()
            .filter(|line| line.starts_with("@@ "))
            .count(),
        2
    );
    assert!(staged.contains("+changed 3"));
    assert!(!staged.contains("+changed 18"));
    assert!(staged.contains("+changed 39"));
    assert!(fixture.git(&["diff", "--", FILE]).is_empty());
}

#[test]
fn regression_post_apply_mismatch_preserves_external_edit_and_restores_pre_state() {
    let (fixture, repo, history) = changed_file("\n", true);
    fixture.git(&["add", FILE]);
    let diff = file_diff(&repo);
    let before = contents(&[3, 18, 39], "\n", true);
    let index = fixture.git(&["diff", "--cached", "--", FILE]);
    let working = fixture.root.join(FILE);
    let script = fixture.root.parent().unwrap().join("bin/git.body");
    let script = fs::read_to_string(script).unwrap();
    let (setup, real_git) = script.trim_end().rsplit_once("\nexec ").unwrap();
    // Reuse the warmed launcher. The isolated command must have its own index;
    // the real staged apply must succeed before the wrapper changes its output.
    fixture.script(
        "git",
        &format!(
            "{setup}\n\
         scratch=0; staged=0\n\
         for arg do\n\
           case \"$arg\" in --work-tree) scratch=1;; --index) staged=1;; esac\n\
         done\n\
         if [ \"$scratch\" = 1 ]; then\n\
           [ -n \"$GIT_INDEX_FILE\" ] && [ \"$staged\" = 0 ] || exit 97\n\
           : > .git/checked-scratch\n\
         elif [ \"$staged\" = 1 ]; then\n\
           {real_git} || exit $?\n\
           printf 'injected mismatch' > file\n\
           printf '%s' \"$$\" > .git/injected-mismatch\n\
           exit 0\n\
         fi\n\
         exec {real_git}"
        ),
    );
    let launcher = SleepingHook::watch_pid(fixture.root.join(".git/injected-mismatch"));
    let rollback = repo.rollback_hunks(&history, &diff, &[1]);
    assert!(fixture.root.join(".git/checked-scratch").exists());
    launcher.assert_gone();
    assert_eq!(fs::read_to_string(working).unwrap(), before);
    let path = fixture.root.join(FILE);
    let revisions = history.revisions(&path).unwrap();
    let saved = revisions
        .iter()
        .find(|revision| history.content(&path, revision.id).unwrap() == b"injected mismatch")
        .expect("unexpected worktree bytes must be recoverable from history");
    assert!(matches!(
        rollback,
        Err(RollbackError::Git(GitError::Failed { stderr, .. }))
            if stderr.starts_with("reverse patch left unexpected worktree or index contents")
                && stderr.contains(&format!("Local History revision {}", saved.id))
    ));
    assert_eq!(fixture.git(&["diff", "--cached", "--", FILE]), index);
    assert!(fixture.git(&["diff", "--", FILE]).is_empty());
}

#[test]
fn regression_apply_race_preserves_the_edit_and_returns_stale_patch() {
    let (fixture, repo, history) = changed_file("\n", false);
    let diff = file_diff(&repo);
    let before = contents(&[3, 18, 39], "\n", false);
    let index = fixture.git(&["show", ":file"]);
    let script = fixture.root.parent().unwrap().join("bin/git.body");
    let script = fs::read_to_string(script).unwrap();
    let (setup, real_git) = script.trim_end().rsplit_once("\nexec ").unwrap();
    fixture.script(
        "git",
        &format!(
            r#"{setup}
apply=0; scratch=0
for arg do
    case "$arg" in apply) apply=1;; --work-tree) scratch=1;; esac
done
if [ "$apply" = 1 ] && [ "$scratch" = 0 ]; then
    printf '!' >> file
    printf '%s' "$$" > .git/stale-apply.pid
fi
exec {real_git}"#
        ),
    );
    let launcher = SleepingHook::watch_pid(fixture.root.join(".git/stale-apply.pid"));
    let rollback = repo.rollback_hunks(&history, &diff, &[2]);
    launcher.assert_gone();

    let path = fixture.root.join(FILE);
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert_eq!(fixture.git(&["show", ":file"]), index);
    let latest = history.revisions(&path).unwrap()[0].id;
    assert_eq!(
        history.content(&path, latest).unwrap(),
        format!("{before}!").as_bytes()
    );
    assert!(
        matches!(rollback, Err(RollbackError::Git(GitError::StalePatch))),
        "{rollback:?}"
    );
}

#[test]
fn refuses_mixed_staged_and_unstaged_changes_without_mutation() {
    let (fixture, repo, history) = changed_file("\n", true);
    let path = fixture.root.join(FILE);
    fs::write(&path, contents(&[3], "\n", true)).unwrap();
    fixture.git(&["add", FILE]);
    let before = contents(&[3, 18, 39], "\n", true);
    fs::write(&path, &before).unwrap();
    let index = fixture.git(&["diff", "--cached", "--", FILE]);
    assert!(matches!(
        repo.rollback_hunks(&history, &file_diff(&repo), &[1]),
        Err(RollbackError::Unsupported {
            reason: "staged and unstaged changes differ",
            ..
        })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert_eq!(fixture.git(&["diff", "--cached", "--", FILE]), index);
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn refuses_a_stale_selected_hunk_after_the_file_is_edited() {
    let (fixture, repo, history) = changed_file("\n", true);
    let displayed = file_diff(&repo);
    let path = fixture.root.join(FILE);
    let changed = contents(&[3, 19, 39], "\n", true);
    fs::write(&path, &changed).unwrap();
    assert!(matches!(
        repo.rollback_hunks(&history, &displayed, &[1]),
        Err(RollbackError::Git(GitError::StalePatch))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn refuses_bad_hunk_numbers_binary_additions_and_deletions() {
    let (fixture, repo, history) = changed_file("\n", true);
    let path = fixture.root.join(FILE);
    let changed = contents(&[3, 18, 39], "\n", true);
    let assert_unsupported = |file: &FileDiff, index| {
        assert!(matches!(
            repo.rollback_hunks(&history, file, &[index]),
            Err(RollbackError::Unsupported { .. })
        ));
    };
    assert_unsupported(&file_diff(&repo), 3);
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);

    fs::write(&path, b"binary\0content").unwrap();
    let binary = file_diff(&repo);
    assert!(binary.binary);
    assert_unsupported(&binary, 0);
    assert_eq!(fs::read(&path).unwrap(), b"binary\0content");

    fs::remove_file(&path).unwrap();
    assert_unsupported(&file_diff(&repo), 0);
    assert!(!path.exists());

    fs::write(fixture.root.join("added"), b"added").unwrap();
    fixture.git(&["add", "added"]);
    let added = repo
        .diff(DiffTarget::WorktreeVsHead, Some(Path::new("added")))
        .unwrap();
    assert_unsupported(&added[0], 0);
    assert_eq!(fixture.git(&["show", ":added"]), b"added");
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn refuses_an_oversized_snapshot_without_applying_a_hunk() {
    let (fixture, repo, history) = changed_file("\n", true);
    let path = fixture.root.join(FILE);
    let mut before = contents(&[3], "\n", true).into_bytes();
    before.extend(std::iter::repeat_n(b'x', 8 * 1024 * 1024));
    fs::write(&path, &before).unwrap();
    assert!(matches!(
        repo.rollback_hunks(&history, &file_diff(&repo), &[0]),
        Err(RollbackError::NotSnapshotted { path }) if path == Path::new(FILE)
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(fixture.git(&["diff", "--cached", "--", FILE]).is_empty());
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn preserves_crlf_under_autocrlf_for_worktree_and_staged_hunks() {
    for staged in [false, true] {
        let (fixture, repo, history) = changed_file("\r\n", true);
        if staged {
            fixture.git(&["add", FILE]);
        }
        let path = fixture.root.join(FILE);
        let diff = file_diff(&repo);
        assert_eq!(diff.hunks.len(), 3);
        let rolled = repo.rollback_hunks(&history, &diff, &[1]).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            contents(&[3, 39], "\r\n", true)
        );
        assert_eq!(
            history.content(&path, rolled.snapshot.unwrap().id).unwrap(),
            contents(&[3, 18, 39], "\r\n", true).into_bytes()
        );
        let remaining: &[usize] = if staged { &[3, 39] } else { &[] };
        assert_eq!(
            fixture.git(&["show", ":file"]),
            contents(remaining, "\n", true).into_bytes()
        );
    }
}

#[test]
fn refuses_a_retargeted_symlink_without_following_it() {
    let fixture = Fixture::new();
    fixture.git(&["config", "core.symlinks", "true"]);
    let path = fixture.root.join(FILE);
    fs::write(fixture.root.join("before"), b"old target").unwrap();
    fs::write(fixture.root.join("after"), b"new target").unwrap();
    symlink("before", &path).unwrap();
    fixture.commit_all("base");
    fs::remove_file(&path).unwrap();
    symlink("after", &path).unwrap();
    let repo = fixture.open(&fixture.root);
    let history = HistoryStore::open(&fixture.settings, Retention::default()).unwrap();
    assert!(matches!(
        repo.rollback_hunks(&history, &file_diff(&repo), &[0]),
        Err(RollbackError::Unsupported { .. })
    ));
    assert_eq!(fs::read_link(&path).unwrap(), Path::new("after"));
    assert_eq!(fs::read(fixture.root.join("after")).unwrap(), b"new target");
    assert!(history.revisions(&path).unwrap().is_empty());
}

#[test]
fn reverses_only_the_final_hunk_without_adding_a_trailing_newline() {
    let (fixture, repo, history) = changed_file("\n", false);
    let diff = file_diff(&repo);
    assert_eq!(diff.hunks.len(), 3);
    let rolled = repo.rollback_hunks(&history, &diff, &[2]).unwrap();
    assert_eq!(rolled.action, RollbackAction::HunksReverted);
    assert_eq!(
        fs::read_to_string(fixture.root.join(FILE)).unwrap(),
        contents(&[3, 18], "\n", false)
    );
}

fn changed_file(newline: &str, trailing: bool) -> (Fixture, Repository, HistoryStore) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, &contents(&[], "\n", trailing), "base");
    if newline == "\r\n" {
        fixture.git(&["config", "core.autocrlf", "true"]);
    }
    fs::write(
        fixture.root.join(FILE),
        contents(&[3, 18, 39], newline, trailing),
    )
    .unwrap();
    let repo = fixture.open(&fixture.root);
    let history = HistoryStore::open(&fixture.settings, Retention::default()).unwrap();
    (fixture, repo, history)
}

fn file_diff(repo: &Repository) -> FileDiff {
    let mut files = repo
        .diff(DiffTarget::WorktreeVsHead, Some(Path::new(FILE)))
        .unwrap();
    assert_eq!(files.len(), 1);
    files.pop().unwrap()
}

fn contents(changed: &[usize], newline: &str, trailing: bool) -> String {
    let mut text = String::new();
    for line in 0..40 {
        let prefix = if changed.contains(&line) {
            "changed"
        } else {
            "line"
        };
        text.push_str(&format!("{prefix} {line}"));
        if line < 39 || trailing {
            text.push_str(newline);
        }
    }
    text
}
