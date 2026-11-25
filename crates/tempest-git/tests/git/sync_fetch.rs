use std::{
    ffi::OsStr,
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use tempest_git::{Cancel, GitError, Progress, SyncError};

use crate::support::{Fixture, RemoteUrl, SleepingHook};

#[test]
fn fetch_all_updates_both_local_transports_and_tags_their_progress() {
    let fixture = Fixture::new();
    let origin = fixture.bare_remote("origin", RemoteUrl::File);
    let team_fork = fixture.bare_remote("team/fork", RemoteUrl::Path);
    seed(&fixture, "origin");
    fixture.git(&["push", "team/fork", "main"]);
    let origin_oid = fixture.remote_commit(&origin, "main", "origin.txt", "origin change");
    let fork_oid = fixture.remote_commit(&team_fork, "main", "fork.txt", "fork change");

    let repo = fixture.open(&fixture.root);
    let mut progress = Vec::new();
    let report = repo
        .fetch_all(&mut |event| progress.push(event), &Cancel::new())
        .unwrap();
    assert_eq!(
        report
            .iter()
            .map(|entry| entry.remote.as_str())
            .collect::<Vec<_>>(),
        ["origin", "team/fork"],
    );
    assert!(
        report.iter().all(|entry| entry.error.is_none()),
        "{report:?}"
    );
    for (remote, oid) in [("origin", origin_oid), ("team/fork", fork_oid)] {
        assert_eq!(
            fixture.git(&["rev-parse", &format!("refs/remotes/{remote}/main")]),
            format!("{oid}\n").as_bytes(),
        );
        assert!(
            progress.iter().any(|event| matches!(
                event, Progress::Phase { remote: source, .. } if source == remote
            )),
            "missing progress phase for {remote}"
        );
    }
}

#[test]
fn a_failed_remote_does_not_prevent_fetching_the_next_one() {
    let fixture = Fixture::new();
    let broken = fixture.bare_remote("broken", RemoteUrl::Path);
    fs::remove_dir_all(broken).unwrap();
    let good = fixture.bare_remote("good", RemoteUrl::File);
    seed(&fixture, "good");
    let expected = fixture.remote_commit(&good, "main", "good.txt", "good change");

    let repo = fixture.open(&fixture.root);
    let report = repo.fetch_all(&mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(report.len(), 2);
    assert_eq!(report[0].remote, "broken");
    assert!(matches!(
        &report[0].error,
        Some(SyncError::Git(GitError::Failed { .. }))
    ));
    assert_eq!(report[1].remote, "good");
    assert!(report[1].error.is_none(), "{report:?}");
    assert_eq!(
        fixture.git(&["rev-parse", "good/main"]),
        format!("{expected}\n").as_bytes()
    );
}

#[test]
fn fetch_all_honors_both_skip_settings_in_git_config_order() {
    let fixture = Fixture::new();
    let modern = fixture.bare_remote("modern", RemoteUrl::Path);
    let legacy = fixture.bare_remote("legacy", RemoteUrl::File);
    fs::remove_dir_all(modern).unwrap();
    fs::remove_dir_all(legacy).unwrap();
    fixture.git(&["config", "remote.modern.skipFetchAll", "true"]);
    fixture.git(&["config", "remote.legacy.skipDefaultUpdate", "yes"]);
    fixture.bare_remote("working", RemoteUrl::Path);
    seed(&fixture, "working");

    let repo = fixture.open(&fixture.root);
    let report = repo.fetch_all(&mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].remote, "working");
    assert!(report[0].error.is_none(), "{report:?}");
    assert!(matches!(
        repo.fetch("modern", &mut |_| {}, &Cancel::new()),
        Err(SyncError::Git(GitError::Failed { .. })),
    ));

    fixture.git(&["config", "remote.legacy.skipFetchAll", "false"]);
    let report = repo.fetch_all(&mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(report.len(), 2);
    assert_eq!(report[0].remote, "legacy");
    assert!(matches!(
        &report[0].error,
        Some(SyncError::Git(GitError::Failed { .. }))
    ));
    assert_eq!(report[1].remote, "working");
    assert!(report[1].error.is_none(), "{report:?}");
}

#[test]
fn single_fetch_refuses_options_urls_and_unknown_remotes() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    for (name, expected) in [
        ("-x", "-x"),
        ("file:///tmp/r", "file:///tmp/r"),
        ("https://user:SECRET@host/repo", "https://***@host/repo"),
        ("unknown", "unknown"),
    ] {
        let error = repo.fetch(name, &mut |_| {}, &Cancel::new()).unwrap_err();
        assert!(matches!(&error, SyncError::UnknownRemote(name) if name == expected));
        assert!(!format!("{error} {error:?}").contains("SECRET"));
    }
}

#[test]
fn cancelling_fetch_reaps_upload_pack_and_stops_fetch_all() {
    for all in [false, true] {
        let fixture = Fixture::new();
        fixture.bare_remote("first", RemoteUrl::File);
        fixture.bare_remote("second", RemoteUrl::Path);
        seed(&fixture, "second");
        fixture.git(&["update-ref", "-d", "refs/remotes/second/main"]);
        let git_dir = fixture.root.join(".git");
        let holder = SleepingHook::install_in(&git_dir, "holding-upload-pack", "");
        fixture.git(&[
            "config",
            "remote.first.uploadpack",
            git_dir.join("holding-upload-pack").to_str().unwrap(),
        ]);
        let repo = fixture.open(&fixture.root);
        let cancel = Cancel::new();
        let result = thread::scope(|scope| {
            let work = scope.spawn(|| {
                if all {
                    repo.fetch_all(&mut |_| {}, &cancel).map(|_| ())
                } else {
                    repo.fetch("first", &mut |_| {}, &cancel)
                }
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while !holder.has_started() && !work.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            cancel.cancel();
            work.join().unwrap()
        });
        holder.assert_gone();
        assert!(matches!(result, Err(SyncError::Cancelled)), "{result:?}");
        assert_no_locks(&git_dir);
        assert_eq!(
            fixture
                .git_output(&[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    "refs/remotes/second/main"
                ])
                .status
                .code(),
            Some(1),
        );
    }
}

#[test]
fn credential_helper_diagnostics_are_redacted_before_progress_or_errors() {
    let fixture = Fixture::new();
    fixture.script(
        "git-remote-tempesttest",
        r#"printf '%s\n' "diagnostic: ...$2" "fatal: could not read Username for '$2': terminal prompts disabled" >&2
exit 128"#,
    );
    fixture.git(&[
        "remote",
        "add",
        "auth",
        "tempesttest://user:SECRET@host/repo",
    ]);

    let repo = fixture.open(&fixture.root);
    let mut progress = Vec::new();
    let error = repo
        .fetch("auth", &mut |event| progress.push(event), &Cancel::new())
        .unwrap_err();
    assert!(matches!(&error, SyncError::AuthRequired { remote } if remote == "auth"));
    assert!(progress.iter().any(|event| matches!(
        event,
        Progress::Message { remote, text }
            if remote == "auth" && text.contains("tempesttest://***@host/repo")
    )));
    assert!(!format!("{progress:?} {error} {error:?}").contains("SECRET"));
}

fn seed(fixture: &Fixture, remote: &str) {
    fs::write(fixture.root.join("base.txt"), "base").unwrap();
    fixture.commit_all("base");
    fixture.git(&["push", remote, "main"]);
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
