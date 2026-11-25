use std::{ffi::OsStr, fs, path::Path};

use tempest_git::{Cancel, GitError, Progress, PushOptions, RefStatus, Reject, SyncError};

use crate::support::{Fixture, RemoteUrl, SleepingHook, install_script};

#[test]
fn pushes_new_up_to_date_and_fast_forward_refs_over_both_transports() {
    for url in [RemoteUrl::File, RemoteUrl::Path] {
        let fixture = Fixture::new();
        let bare = fixture.bare_remote("origin", url);
        let head = fixture.commit_file("base", "base", "base");
        let repo = fixture.open(&fixture.root);
        let first = repo
            .push(&to_origin(), &mut |_| {}, &Cancel::new())
            .unwrap();
        assert_eq!(first.branch, "main");
        assert_eq!(first.remote, "origin");
        assert!(first.upstream_set);
        assert_eq!(first.refs.len(), 1);
        assert_eq!(first.refs[0].source.as_deref(), Some("refs/heads/main"));
        assert_eq!(first.refs[0].destination, "refs/heads/main");
        assert_eq!(first.refs[0].status, RefStatus::New);
        assert_eq!(
            fixture.git_text(&["config", "branch.main.merge"]),
            "refs/heads/main",
        );
        assert_eq!(remote_head(&fixture, &bare, "main"), head);

        let options = PushOptions::default();
        let second = repo.push(&options, &mut |_| {}, &Cancel::new()).unwrap();
        assert!(!second.upstream_set);
        assert_eq!(second.refs[0].status, RefStatus::UpToDate);
        let next = fixture.commit_file("next", "next", "next");
        let mut progress = Vec::new();
        let updated = repo
            .push(&options, &mut |event| progress.push(event), &Cancel::new())
            .unwrap();
        assert_eq!(updated.refs[0].status, RefStatus::FastForward);
        assert_eq!(remote_head(&fixture, &bare, "main"), next);
        assert!(
            progress
                .iter()
                .any(|event| matches!(event, Progress::Phase { remote, .. } if remote == "origin"))
        );
    }
}

#[test]
fn reports_both_non_fast_forward_reasons_over_both_transports() {
    for url in [RemoteUrl::File, RemoteUrl::Path] {
        let fixture = Fixture::new();
        let bare = fixture.bare_remote("origin", url);
        fixture.commit_file("base", "base", "base");
        fixture.git(&["push", "-u", "origin", "main"]);
        let remote = fixture.remote_commit(&bare, "main", "remote", "remote");
        fixture.commit_file("local", "local", "local");
        let repo = fixture.open(&fixture.root);
        for fetch_first in [true, false] {
            if !fetch_first {
                fixture.git(&["fetch", "origin"]);
            }
            let report = repo
                .push(&PushOptions::default(), &mut |_| {}, &Cancel::new())
                .unwrap();
            assert_eq!(
                report.refs[0].status,
                RefStatus::Rejected(Reject::NonFastForward { fetch_first }),
            );
            assert_eq!(remote_head(&fixture, &bare, "main"), remote);
        }
    }
}

#[test]
fn reports_a_remote_hook_rejection_over_both_transports() {
    for url in [RemoteUrl::File, RemoteUrl::Path] {
        let fixture = Fixture::new();
        let bare = fixture.bare_remote("origin", url);
        let head = fixture.commit_file("base", "base", "base");
        fixture.git(&["push", "-u", "origin", "main"]);
        install_script(&bare.join("hooks/pre-receive"), "exit 1");
        fixture.commit_file("next", "next", "next");
        let report = fixture
            .open(&fixture.root)
            .push(&PushOptions::default(), &mut |_| {}, &Cancel::new())
            .unwrap();
        assert_eq!(
            report.refs[0].status,
            RefStatus::RemoteRejected("pre-receive hook declined".into()),
        );
        assert_eq!(remote_head(&fixture, &bare, "main"), head);
    }
}

#[test]
fn explicit_refspec_only_pushes_the_current_branch_even_with_matching_config() {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", RemoteUrl::Path);
    let base = fixture.commit_file("base", "base", "base");
    fixture.git(&["branch", "other"]);
    fixture.git(&["push", "origin", "other"]);
    fixture.git(&["switch", "other"]);
    fixture.commit_file("other", "other", "other");
    fixture.git(&["switch", "main"]);
    let main = fixture.commit_file("main", "main", "main");
    fixture.git(&["config", "push.default", "matching"]);
    let report = fixture
        .open(&fixture.root)
        .push(&to_origin(), &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(report.refs.len(), 1);
    assert_eq!(remote_head(&fixture, &bare, "main"), main);
    assert_eq!(remote_head(&fixture, &bare, "other"), base);
}

#[test]
fn uses_the_upstream_branch_only_for_its_remote() {
    let fixture = Fixture::new();
    let origin = fixture.bare_remote("origin", RemoteUrl::File);
    let fork = fixture.bare_remote("team/fork", RemoteUrl::Path);
    fixture.commit_file("base", "base", "base");
    fixture.git(&["push", "-u", "origin", "main:refs/heads/review/main"]);
    let head = fixture.commit_file("next", "next", "next");
    let repo = fixture.open(&fixture.root);

    let report = repo
        .push(&to_origin(), &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(report.refs[0].destination, "refs/heads/review/main");
    assert!(!report.upstream_set);
    assert_eq!(remote_head(&fixture, &origin, "review/main"), head);

    let options = PushOptions {
        remote: Some("team/fork".into()),
        set_upstream: true,
        ..PushOptions::default()
    };
    let report = repo.push(&options, &mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(report.refs[0].destination, "refs/heads/main");
    assert!(report.upstream_set);
    assert_eq!(remote_head(&fixture, &fork, "main"), head);
}

#[test]
fn refuses_missing_upstream_detached_head_and_unconfigured_remotes() {
    let fixture = Fixture::new();
    fixture.commit_file("base", "base", "base");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    assert!(matches!(
        repo.push(&PushOptions::default(), &mut |_| {}, &cancel),
        Err(SyncError::NoUpstream),
    ));
    for (input, expected) in [
        ("-x", "-x"),
        ("file:///tmp/r", "file:///tmp/r"),
        ("https://user:SECRET@host/repo", "https://***@host/repo"),
    ] {
        let options = PushOptions {
            remote: Some(input.into()),
            ..PushOptions::default()
        };
        let error = repo.push(&options, &mut |_| {}, &cancel).unwrap_err();
        assert!(matches!(&error, SyncError::UnknownRemote(remote) if remote == expected));
        assert!(!format!("{error} {error:?}").contains("SECRET"));
    }
    fixture.git(&["switch", "--detach"]);
    assert!(matches!(
        repo.push(&to_origin(), &mut |_| {}, &cancel),
        Err(SyncError::DetachedHead),
    ));
}

#[test]
fn missing_remote_repo_returns_a_git_failure() {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", RemoteUrl::Path);
    fixture.commit_file("base", "base", "base");
    fs::remove_dir_all(bare).unwrap();
    assert!(matches!(
        fixture
            .open(&fixture.root)
            .push(&to_origin(), &mut |_| {}, &Cancel::new()),
        Err(SyncError::Git(GitError::Failed { .. })),
    ));
}

#[test]
fn cancelling_push_reaps_the_hook_and_leaves_the_remote_unchanged() {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", RemoteUrl::File);
    let head = fixture.commit_file("base", "base", "base");
    fixture.git(&["push", "-u", "origin", "main"]);
    fixture.commit_file("next", "next", "next");
    let holder = SleepingHook::install_in(&bare.join("hooks"), "pre-receive", "");
    let repo = fixture.open(&fixture.root);
    let cancel = Cancel::new();
    let result = holder.cancel_while_running(&cancel, || {
        repo.push(&PushOptions::default(), &mut |_| {}, &cancel)
    });
    assert!(matches!(result, Err(SyncError::Cancelled)), "{result:?}");
    assert_eq!(remote_head(&fixture, &bare, "main"), head);
    assert_no_locks(&bare);
    assert_no_locks(&fixture.root.join(".git"));
}

fn to_origin() -> PushOptions {
    PushOptions {
        remote: Some("origin".into()),
        ..PushOptions::default()
    }
}

fn remote_head(fixture: &Fixture, bare: &Path, branch: &str) -> String {
    fixture.git_text(&[
        "-C",
        bare.to_str().unwrap(),
        "rev-parse",
        &format!("refs/heads/{branch}"),
    ])
}

fn assert_no_locks(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        assert_ne!(entry.path().extension(), Some(OsStr::new("lock")));
        if entry.file_type().unwrap().is_dir() {
            assert_no_locks(&entry.path());
        }
    }
}
