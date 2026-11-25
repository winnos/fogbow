use std::{fs, path::Path};

use tempest_git::{
    Cancel, Entry, GitError, Integrate, PushOptions, RefStatus, Region, Reject, Sequence,
    SyncError, ThreeWay, UpdateOutcome,
};

use crate::{
    support::RemoteUrl,
    sync_pull::{assert_conflict, conflicting, hold_fetch, seeded},
};

#[test]
fn fetches_both_remotes_including_a_slash_name_and_integrates_only_the_upstream() {
    let (fixture, origin, base) = seeded(RemoteUrl::File);
    let fork = fixture.bare_remote("team/fork", RemoteUrl::Path);
    fixture.git(&["push", "team/fork", "main"]);
    let upstream = fixture.remote_commit(&origin, "main", "remote", "remote");
    let fork_tip = fixture.remote_commit(&fork, "main", "fork", "fork");

    let outcome = fixture
        .open(&fixture.root)
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::Integrated { head, before: Some(before), after }
        if head == upstream && before == base && after == upstream)
    );
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), upstream);
    assert_eq!(
        fixture.git_text(&["rev-parse", "refs/remotes/team/fork/main"]),
        fork_tip
    );
    assert!(!fixture.root.join("fork").exists());
}

#[test]
fn merge_conflict_is_readable_by_the_existing_three_way_api_and_can_be_aborted() {
    let (fixture, local) = conflicting();
    let repo = fixture.open(&fixture.root);
    let outcome = repo
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_conflict(Integrate::Merge, outcome);
    let status = repo.status().unwrap();
    let [entry @ Entry::Conflicted { path, .. }] = status.entries.as_slice() else {
        panic!("expected a conflicted entry, got {:?}", status.entries);
    };
    assert_eq!(path, Path::new("base"));
    assert_eq!(
        repo.conflict_three_way(entry).unwrap(),
        ThreeWay::Regions(vec![Region::Conflict {
            base: Some(b"base\n".to_vec()),
            ours: b"local\n".to_vec(),
            theirs: b"upstream\n".to_vec(),
        }]),
    );
    repo.sequence_abort().unwrap();
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
}

#[test]
fn rebase_conflict_stops_in_the_existing_sequence() {
    let (fixture, local) = conflicting();
    let repo = fixture.open(&fixture.root);
    let outcome = repo
        .update_project(Integrate::Rebase, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_conflict(Integrate::Rebase, outcome);
    repo.sequence_abort().unwrap();
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
}

#[test]
fn broken_secondary_remotes_prevent_integration_and_report_the_first_failure() {
    let (fixture, origin, base) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&origin, "main", "remote", "remote");
    let local = fixture.commit_file("local", "local", "local");
    for name in ["z-broken", "z-later"] {
        let broken = fixture.bare_remote(name, RemoteUrl::Path);
        fs::remove_dir_all(broken).unwrap();
    }
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = repo
        .update_project(Integrate::Merge, &mut |_| {}, &cancel)
        .unwrap();
    assert!(
        matches!(outcome, UpdateOutcome::FetchFailed { remote, error: SyncError::Git(GitError::Failed { .. }) }
        if remote == "z-broken")
    );
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), local);
    assert_ne!(upstream, base);
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);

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
        fixture.git_text(&[
            "-C",
            origin.to_str().unwrap(),
            "rev-parse",
            "refs/heads/main"
        ]),
        upstream
    );
}

#[test]
fn upstream_fetch_failure_takes_precedence_over_an_earlier_failure() {
    let (fixture, origin, base) = seeded(RemoteUrl::Path);
    let broken = fixture.bare_remote("earlier", RemoteUrl::File);
    fs::remove_dir_all(origin).unwrap();
    fs::remove_dir_all(broken).unwrap();
    let outcome = fixture
        .open(&fixture.root)
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(matches!(outcome, UpdateOutcome::FetchFailed { remote, .. } if remote == "origin"));
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
}

#[test]
fn an_excluded_broken_remote_does_not_prevent_update() {
    let (fixture, origin, _) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&origin, "main", "remote", "remote");
    let skipped = fixture.bare_remote("skipped", RemoteUrl::Path);
    fs::remove_dir_all(skipped).unwrap();
    fixture.git(&["config", "remote.skipped.skipFetchAll", "true"]);
    let outcome = fixture
        .open(&fixture.root)
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(matches!(outcome, UpdateOutcome::Integrated { head, .. } if head == upstream));
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), upstream);
}

#[test]
fn update_reports_no_upstream_if_fetch_all_prunes_the_tracking_ref() {
    let (fixture, origin, base) = seeded(RemoteUrl::File);
    fixture.git(&[
        "-C",
        origin.to_str().unwrap(),
        "update-ref",
        "-d",
        "refs/heads/main",
    ]);
    fixture.git(&["config", "fetch.prune", "true"]);
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.update_project(Integrate::Merge, &mut |_| {}, &Cancel::new()),
        Err(SyncError::NoUpstream),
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
fn cancelling_the_second_fetch_reaps_the_holder_and_leaves_head_unchanged() {
    let (fixture, origin, base) = seeded(RemoteUrl::Path);
    let second = fixture.bare_remote("second", RemoteUrl::File);
    fixture.git(&["push", "second", "main"]);
    let upstream = fixture.remote_commit(&origin, "main", "remote", "remote");
    fixture.remote_commit(&second, "main", "second", "second");
    let holder = hold_fetch(&fixture, "second");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let outcome = holder.cancel_while_running(&cancel, || {
        repo.update_project(Integrate::Merge, &mut |_| {}, &cancel)
    });
    assert!(matches!(outcome, Err(SyncError::Cancelled)), "{outcome:?}");
    assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), base);
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), upstream);
    assert_eq!(fixture.git_text(&["rev-parse", "second/main"]), base);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn regression_update_fetches_an_upstream_excluded_from_fetch_all() {
    assert_excluded_upstream_is_fetched("skipFetchAll");
}

#[test]
fn regression_update_fetches_an_upstream_excluded_from_default_update() {
    assert_excluded_upstream_is_fetched("skipDefaultUpdate");
}

fn assert_excluded_upstream_is_fetched(exclusion: &str) {
    let (fixture, bare, _) = seeded(RemoteUrl::Path);
    let upstream = fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.git(&["config", &format!("remote.origin.{exclusion}"), "true"]);
    let repo = fixture.open(&fixture.root);
    let outcome = repo
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert!(
        matches!(&outcome, UpdateOutcome::Integrated { head, .. } if head == &upstream),
        "{exclusion}: {outcome:?}"
    );
}
