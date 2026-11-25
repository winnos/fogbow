use tempest_git::{Cancel, Integrate, PushOptions, SyncError, UpdateOutcome};

use crate::support::{Fixture, SleepingHook};

// A remote helper that behaves like an authenticating transport: it asks
// Git's credential machinery for the URL it was given, and when that fails or
// the credentials are refused it reports the full URL, userinfo included.
const HELPER: &str = r#"url="$2"
printf 'url=%s\n\n' "$url" | git credential fill > /dev/null || exit 128
printf '%s\n' "remote: checking $url" "fatal: Authentication failed for '$url'" >&2
exit 128"#;

#[test]
fn push_pull_and_update_never_expose_url_credentials_or_helper_failures() {
    for url in [
        "tempesttest://user:SECRET@host/repo",
        "tempesttest://SECRET-TOKEN@host/repo",
    ] {
        let fixture = Fixture::new();
        fixture.script("git-remote-tempesttest", HELPER);
        fixture.commit_file("base", "base", "base");
        fixture.git(&["remote", "add", "auth", url]);
        let asked = fixture.root.join(".git/credential-helper-asked");
        fixture.git(&[
            "config",
            "credential.helper",
            &format!("!f() {{ : > '{}'; exit 1; }}; f", asked.display()),
        ]);
        fixture.git(&["config", "branch.main.remote", "auth"]);
        fixture.git(&["config", "branch.main.merge", "refs/heads/main"]);
        let head = fixture.git_text(&["rev-parse", "HEAD"]);
        let repo = fixture.open(&fixture.root);
        let mut progress = Vec::new();

        let options = PushOptions {
            remote: Some("auth".into()),
            set_upstream: true,
            ..PushOptions::default()
        };
        let push = repo
            .push(&options, &mut |event| progress.push(event), &Cancel::new())
            .unwrap_err();
        assert!(
            matches!(&push, SyncError::AuthRequired { remote } if remote == "auth"),
            "{url}: {push:?}"
        );

        let mut outcomes = Vec::new();
        for integrate in [Integrate::Merge, Integrate::Rebase] {
            outcomes.push(
                repo.pull(integrate, &mut |event| progress.push(event), &Cancel::new())
                    .unwrap(),
            );
            outcomes.push(
                repo.update_project(integrate, &mut |event| progress.push(event), &Cancel::new())
                    .unwrap(),
            );
        }
        for outcome in &outcomes {
            assert!(
                matches!(
                    outcome,
                    UpdateOutcome::FetchFailed {
                        remote,
                        error: SyncError::AuthRequired { .. },
                    } if remote == "auth"
                ),
                "{url}: {outcome:?}"
            );
        }
        assert!(!progress.is_empty(), "{url}: no diagnostics were streamed");
        let fetch_failures: Vec<_> = outcomes
            .iter()
            .filter_map(|outcome| match outcome {
                UpdateOutcome::FetchFailed { error, .. } => Some(error.to_string()),
                _ => None,
            })
            .collect();
        let observed = format!("{progress:?} {push} {push:?} {outcomes:?} {fetch_failures:?}");
        assert!(!observed.contains("SECRET"), "{url}: {observed}");
        // Git asks helpers only when the URL lacks a password.
        assert_eq!(asked.exists(), !url.contains("user:"), "{url}");
        assert_eq!(fixture.git_text(&["rev-parse", "HEAD"]), head);
    }
}

#[test]
fn regression_transport_redacts_credential_protocol_fields() {
    let fixture = Fixture::new();
    fixture.script("git-remote-tempesttest", r#"printf '%s' "$$" > .git/transport.pid
marker='FIXTURE-MARKER'
printf 'remote: password=%s\nusername=%s\noauth_refresh_token=%s\npassword_expiry_utc=987654321\n' "$marker" "$marker" "$marker" >&2
exit 1"#);
    fixture.commit_file("base", "base", "base");
    fixture.git(&["remote", "add", "auth", "tempesttest://host/repo"]);
    let mut progress = Vec::new();
    let transport = SleepingHook::watch_pid(fixture.root.join(".git/transport.pid"));
    let error = fixture
        .open(&fixture.root)
        .fetch("auth", &mut |event| progress.push(event), &Cancel::new())
        .unwrap_err();
    transport.assert_gone();
    assert!(!progress.is_empty());
    let observed = format!("{progress:?} {error} {error:?}");
    assert!(
        !observed.contains("FIXTURE-MARKER") && !observed.contains("987654321"),
        "{observed}"
    );
}

#[test]
fn regression_integration_redacts_stderr_in_display_and_debug() {
    let (fixture, bare, _) = crate::sync_pull::seeded(crate::support::RemoteUrl::Path);
    fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.commit_file("local", "local", "local");
    let launcher = fixture.root.parent().unwrap().join("bin/git.body");
    let launcher = std::fs::read_to_string(launcher).unwrap();
    let (setup, real_git) = launcher.trim_end().rsplit_once("\nexec ").unwrap();
    // Refuse from the warmed launcher before a merge sequence can start.
    fixture.script(
        "git",
        &format!(
            r#"{setup}
for arg do
if [ "$arg" = merge ]; then
printf '%s' "$$" > .git/integration.pid
printf '%s\n' 'fatal: https://test:FIXTURE-MARKER@host.invalid/repo' >&2
exit 1
fi
done
exec {real_git}"#
        ),
    );
    let integration = SleepingHook::watch_pid(fixture.root.join(".git/integration.pid"));
    let outcome = fixture
        .open(&fixture.root)
        .pull(Integrate::Merge, &mut |_| {}, &Cancel::new());
    integration.assert_gone();
    let error = outcome.unwrap_err();
    assert!(matches!(
        error,
        SyncError::Git(tempest_git::GitError::Failed { .. })
    ));
    let observed = format!("{error} {error:?}");
    assert!(!observed.contains("FIXTURE-MARKER"), "{observed}");
}

#[test]
fn regression_push_options_debug_redacts_remote_userinfo() {
    let options = PushOptions {
        remote: Some("https://test:FIXTURE-MARKER@host.invalid/repo".into()),
        ..PushOptions::default()
    };
    let observed = format!("{options:?}");
    assert!(!observed.contains("FIXTURE-MARKER"), "{observed}");
}

#[test]
fn regression_fetch_all_and_update_redact_remote_names() {
    let (fixture, bare, _) = crate::sync_pull::seeded(crate::support::RemoteUrl::Path);
    let name = "https://test:FIXTURE-MARKER@host.invalid/repo";
    fixture.git(&[
        "config",
        "--local",
        &format!("remote.{name}.url"),
        bare.to_str().unwrap(),
    ]);
    let repo = fixture.open(&fixture.root);
    assert!(repo.remotes().unwrap().iter().any(|remote| remote == name));

    let fetched = repo.fetch_all(&mut |_| {}, &Cancel::new()).unwrap();
    let failure = fetched
        .iter()
        .find(|entry| matches!(entry.error, Some(SyncError::UnknownRemote(_))))
        .unwrap();
    let update = repo
        .update_project(Integrate::Merge, &mut |_| {}, &Cancel::new())
        .unwrap();
    let UpdateOutcome::FetchFailed {
        remote,
        error: SyncError::UnknownRemote(_),
    } = &update
    else {
        panic!("expected an unknown remote failure: {update:?}");
    };
    let redacted = "https://***@host.invalid/repo";
    assert_eq!(
        (failure.remote.as_str(), remote.as_str()),
        (redacted, redacted)
    );
    assert!(!format!("{fetched:?} {update:?}").contains("FIXTURE-MARKER"));
}
