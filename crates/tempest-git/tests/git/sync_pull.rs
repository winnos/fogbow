use std::{
    fs,
    path::{Path, PathBuf},
};

use tempest_git::{
    BlockReason, Cancel, Entry, GitError, Integrate, PushOptions, RefStatus, Reject, Sequence,
    StopReason, SyncError, UpdateOutcome,
};

use crate::support::{Fixture, RemoteUrl, SleepingHook};

#[test]
fn merge_pull_fast_forwards_over_both_local_transports() {
    for url in [RemoteUrl::File, RemoteUrl::Path] {
        let (fixture, bare, base) = seeded(url);
        let next = fixture.remote_commit(&bare, "main", "next", "next");
        // The explicit merge mode takes precedence over pull.rebase.
        fixture.git(&["config", "pull.rebase", "true"]);
        let repo = fixture.open(&fixture.root);
        let outcome = repo
            .pull(Integrate::Merge, &mut |_| {}, &Cancel::new())
            .unwrap();
        assert!(
            matches!(outcome, UpdateOutcome::Integrated { head, before: Some(before), after }
            if head == next && before == base && after == next)
        );
        assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), next);
    }
}

#[test]
fn merge_pull_preserves_both_parents_when_histories_diverge() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
    let local = fixture.commit_file("local", "local", "local");
    fixture.git(&["config", "pull.rebase", "true"]);
    let outcome = fixture
        .open(&fixture.root)
        .pull(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    let head = fixture.git_text(&["rev-parse", "HEAD"]);
    assert!(
        matches!(outcome, UpdateOutcome::Integrated { head: integrated, before: Some(before), after }
        if integrated == head && before == base && after == upstream)
    );
    assert_eq!(
        fixture.git_text(&["show", "-s", "--format=%P", "HEAD"]),
        format!("{local} {upstream}")
    );
}

#[test]
fn rebase_pull_replays_local_commits_on_updated_upstream() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
    let local = fixture.commit_file("local", "local", "local commit");
    let outcome = fixture
        .open(&fixture.root)
        .pull(Integrate::Rebase, &mut |_| {}, &Cancel::new())
        .unwrap();
    let head = fixture.git_text(&["rev-parse", "HEAD"]);
    assert!(
        matches!(outcome, UpdateOutcome::Integrated { head: integrated, before: Some(before), after }
        if integrated == head && before == base && after == upstream)
    );
    assert_ne!(head, local);
    assert_eq!(
        fixture.git_text(&["show", "-s", "--format=%P", "HEAD"]),
        upstream
    );
    assert_eq!(
        fixture.git_text(&["log", "-1", "--format=%s"]),
        "local commit"
    );
}

#[test]
fn rebase_pull_drops_the_old_upstream_after_a_force_update() {
    let (fixture, bare, base) = seeded(RemoteUrl::File);
    let old_upstream = fixture.remote_commit(&bare, "main", "old-upstream", "obsolete");
    fixture.git(&["fetch", "origin"]);
    fixture.git(&["merge", "--ff-only", "origin/main"]);
    fixture.commit_file("local", "local", "local commit");

    fixture.git(&["switch", "-c", "rewrite", &base]);
    let new_upstream = fixture.commit_file("new-upstream", "rewritten", "new upstream");
    fixture.git(&["push", bare.to_str().unwrap(), "+rewrite:refs/heads/main"]);
    fixture.git(&["switch", "main"]);
    assert_eq!(
        fixture.git_text(&["rev-parse", "origin/main"]),
        old_upstream
    );

    let outcome = fixture
        .open(&fixture.root)
        .pull(Integrate::Rebase, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::Integrated { before: Some(before), after, .. }
        if before == old_upstream && after == new_upstream)
    );
    assert_eq!(
        fixture.git_text(&["show", "-s", "--format=%P", "HEAD"]),
        new_upstream
    );
    assert_eq!(
        fixture.git_text(&["log", "-1", "--format=%s"]),
        "local commit"
    );
    assert!(!fixture.root.join("old-upstream").exists());
    assert_eq!(fs::read(fixture.root.join("local")).unwrap(), b"local");
}

#[test]
fn already_up_to_date_returns_before_checking_for_local_changes() {
    let (fixture, _, _) = seeded(RemoteUrl::Path);
    let local = fixture.commit_file("local", "local", "local");
    fs::write(fixture.root.join("base"), "dirty").unwrap();
    let repo = fixture.open(&fixture.root);
    for mode in [Integrate::Merge, Integrate::Rebase] {
        assert!(matches!(
            repo.pull(mode, &mut |_| {}, &Cancel::new()),
            Ok(UpdateOutcome::UpToDate),
        ));
    }
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
    assert_eq!(fs::read(fixture.root.join("base")).unwrap(), b"dirty");
}

#[test]
fn conflicts_surface_through_existing_merge_and_rebase_sequences() {
    for mode in [Integrate::Merge, Integrate::Rebase] {
        let (fixture, local) = conflicting();
        let repo = fixture.open(&fixture.root);
        let outcome = repo.pull(mode, &mut |_| {}, &Cancel::new()).unwrap();
        assert_conflict(mode, outcome);
        assert!(matches!(
            repo.status().unwrap().entries.as_slice(),
            [Entry::Conflicted { path, .. }] if path == Path::new("base"),
        ));
        repo.sequence_abort().unwrap();
        assert_eq!(repo.sequence().unwrap(), Sequence::None);
        assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
    }
}

#[test]
fn tracked_changes_block_pull_and_the_fetched_tip_cannot_be_force_pushed() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
    let local = fixture.commit_file("local", "local", "local commit");
    fs::write(fixture.root.join("base"), "dirty").unwrap();
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), base);
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = repo.pull(Integrate::Merge, &mut |_| {}, &cancel).unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::Blocked { reason: BlockReason::LocalChanges(paths) }
        if paths == [PathBuf::from("base")])
    );
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
    assert_eq!(fs::read(fixture.root.join("base")).unwrap(), b"dirty");

    let options = PushOptions {
        force_with_lease: true,
        ..PushOptions::default()
    };
    let report = repo.push(&options, &mut |_| {}, &cancel).unwrap();
    assert_eq!(report.refs.len(), 1);
    assert_eq!(
        report.refs[0].status,
        RefStatus::Rejected(Reject::NotIntegrated)
    );
    assert_eq!(
        fixture.git_text(&["-C", bare.to_str().unwrap(), "rev-parse", "refs/heads/main"]),
        upstream
    );
}

#[test]
fn untracked_files_block_rebase_and_survive_a_noncolliding_merge() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
    fs::write(fixture.root.join("untracked"), "keep").unwrap();
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = repo.pull(Integrate::Rebase, &mut |_| {}, &cancel).unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::Blocked { reason: BlockReason::Untracked(paths) }
        if paths == [PathBuf::from("untracked")])
    );
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
    let outcome = repo.pull(Integrate::Merge, &mut |_| {}, &cancel).unwrap();
    assert!(matches!(outcome, UpdateOutcome::Integrated { head, .. } if head == upstream));
    assert_eq!(fs::read(fixture.root.join("untracked")).unwrap(), b"keep");
}

#[test]
fn merge_block_reports_only_untracked_paths_that_would_be_overwritten() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "would overwrite", "incoming");
    fs::write(fixture.root.join("would overwrite"), "keep").unwrap();
    fs::write(fixture.root.join("unrelated"), "keep too").unwrap();
    let repo = fixture.open(&fixture.root);
    let outcome = repo
        .pull(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::Blocked { reason: BlockReason::Untracked(paths) }
        if paths == [PathBuf::from("would overwrite")])
    );
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
    assert_eq!(
        fs::read(fixture.root.join("would overwrite")).unwrap(),
        b"keep"
    );
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn detached_head_active_sequence_and_no_upstream_stop_before_fetch() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    fixture.remote_commit(&bare, "main", "remote", "remote");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();

    fixture.git(&["switch", "--detach"]);
    assert!(matches!(
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel),
        Err(SyncError::DetachedHead)
    ));
    fixture.git(&["switch", "-c", "topic"]);
    assert!(matches!(
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel),
        Err(SyncError::NoUpstream)
    ));
    fixture.commit_file("topic", "topic", "topic");
    fixture.git(&["switch", "main"]);
    fixture.git(&["merge", "--no-ff", "--no-commit", "topic"]);
    assert!(matches!(
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel),
        Err(SyncError::Git(GitError::SequenceInProgress))
    ));
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), base);
    repo.sequence_abort().unwrap();
}

#[test]
fn pull_reports_failed_fetch_and_leaves_head_untouched() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    fs::remove_dir_all(bare).unwrap();
    let outcome = fixture
        .open(&fixture.root)
        .pull(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::FetchFailed { remote, error: SyncError::Git(GitError::Failed { .. }) }
        if remote == "origin")
    );
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
}

#[test]
fn pull_reports_no_upstream_when_fetch_prunes_the_tracking_ref() {
    let (fixture, bare, base) = seeded(RemoteUrl::Path);
    fixture.git(&[
        "-C",
        bare.to_str().unwrap(),
        "update-ref",
        "-d",
        "refs/heads/main",
    ]);
    fixture.git(&["config", "fetch.prune", "true"]);
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.pull(Integrate::Rebase, &mut |_| {}, &Cancel::new()),
        Err(SyncError::NoUpstream)
    ));
    assert_eq!(
        fixture
            .git_output(&[
                "show-ref",
                "--verify",
                "--quiet",
                "refs/remotes/origin/main"
            ])
            .status
            .code(),
        Some(1),
    );
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
}

#[test]
fn cancelling_pull_reaps_the_held_fetch_without_starting_a_sequence() {
    let (fixture, bare, base) = seeded(RemoteUrl::File);
    fixture.remote_commit(&bare, "main", "remote", "remote");
    let holder = hold_fetch(&fixture, "origin");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = holder.cancel_while_running(&cancel, || {
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel)
    });
    assert!(matches!(outcome, Err(SyncError::Cancelled)), "{outcome:?}");
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), base);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn cancelling_during_integration_status_reports_cancelled() {
    for update in [false, true] {
        let (fixture, bare, base) = seeded(RemoteUrl::File);
        let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
        let repo = fixture.open(&fixture.root);
        let holder = SleepingHook::install(
            &fixture,
            "fsmonitor",
            &format!(
                "[ \"$(git rev-parse origin/main)\" = {upstream} ] || exit 0\n\
                 [ ! -e .git/hooks/fsmonitor.pid ] || exit 0"
            ),
        );
        fixture.git(&["config", "core.fsmonitor", ".git/hooks/fsmonitor"]);
        let cancel = Cancel::new();
        let outcome = holder.cancel_while_running(&cancel, || {
            if update {
                repo.update_project(Integrate::Merge, &mut |_| {}, &cancel)
            } else {
                repo.pull(Integrate::Merge, &mut |_| {}, &cancel)
            }
        });
        assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
        assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
        assert!(matches!(outcome, Err(SyncError::Cancelled)), "{outcome:?}");
    }
}

pub(super) fn seeded(url: RemoteUrl) -> (Fixture, PathBuf, String) {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", url);
    let base = fixture.commit_file("base", "base\n", "base");
    fixture.git(&["push", "-u", "origin", "main"]);
    (fixture, bare, base)
}

pub(super) fn conflicting() -> (Fixture, String) {
    let (fixture, bare, _) = seeded(RemoteUrl::Path);
    fixture.remote_commit(&bare, "main", "base", "upstream\n");
    let local = fixture.commit_file("base", "local\n", "local");
    (fixture, local)
}

pub(super) fn assert_conflict(mode: Integrate, outcome: UpdateOutcome) {
    match (mode, outcome) {
        (Integrate::Merge, UpdateOutcome::Stopped(Sequence::Merge { .. })) => {}
        (
            Integrate::Rebase,
            UpdateOutcome::Stopped(Sequence::Rebase {
                reason: StopReason::Conflict { paths },
                ..
            }),
        ) => assert_eq!(paths, [PathBuf::from("base")]),
        (_, outcome) => panic!("unexpected pull outcome: {outcome:?}"),
    }
}

pub(super) fn hold_fetch(fixture: &Fixture, remote: &str) -> SleepingHook {
    let git_dir = fixture.root.join(".git");
    let holder = SleepingHook::install_in(&git_dir, "holding-upload-pack", "");
    fixture.git(&[
        "config",
        &format!("remote.{remote}.uploadpack"),
        git_dir.join("holding-upload-pack").to_str().unwrap(),
    ]);
    holder
}

#[test]
fn regression_merge_pull_preserves_ignored_file() {
    assert_ignored_file_survives(false);
}

#[test]
fn regression_merge_update_preserves_ignored_file() {
    assert_ignored_file_survives(true);
}

fn assert_ignored_file_survives(update: bool) {
    let (fixture, bare, _) = seeded(RemoteUrl::Path);
    let base = fixture.commit_file(".gitignore", "local.conf\n", "ignore local config");
    fixture.git(&["push", "origin", "main"]);
    fixture.git(&["switch", "-c", "remote-change"]);
    let local = fixture.root.join("local.conf");
    fs::write(&local, "upstream").unwrap();
    fixture.git(&["add", "-f", "local.conf"]);
    fixture.git(&["commit", "-m", "track local config"]);
    fixture.git(&["push", bare.to_str().unwrap(), "HEAD:refs/heads/main"]);
    fixture.git(&["switch", "main"]);
    fs::write(&local, "local-only").unwrap();
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = if update {
        repo.update_project(Integrate::Merge, &mut |_| {}, &cancel)
    } else {
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel)
    };
    assert_eq!(fs::read(&local).unwrap(), b"local-only");
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
    let error = outcome.unwrap_err();
    assert!(
        matches!(
            &error,
            SyncError::Git(GitError::IgnoredCheckout { path }) if path == Path::new("local.conf")
        ),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(!message.contains("Rebase"), "{message}");
    assert!(
        message.contains("would overwrite an ignored path: local.conf"),
        "{message}"
    );
}

#[test]
fn regression_merge_pull_subject_names_the_tracking_branch() {
    assert_merge_subject(false);
}

#[test]
fn regression_merge_update_subject_names_the_tracking_branch() {
    assert_merge_subject(true);
}

fn assert_merge_subject(update: bool) {
    let (fixture, bare, _) = seeded(RemoteUrl::Path);
    fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.commit_file("local", "local", "local");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = if update {
        repo.update_project(Integrate::Merge, &mut |_| {}, &cancel)
    } else {
        repo.pull(Integrate::Merge, &mut |_| {}, &cancel)
    };
    assert!(
        matches!(outcome, Ok(UpdateOutcome::Integrated { .. })),
        "{outcome:?}"
    );
    assert_eq!(
        fixture.git_text(&["log", "-1", "--format=%s"]),
        "Merge remote-tracking branch 'origin/main'"
    );
}
