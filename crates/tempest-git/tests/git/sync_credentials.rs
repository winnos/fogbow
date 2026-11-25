use tempest_git::{Cancel, Integrate, PushOptions, SyncError, UpdateOutcome};

use crate::support::Fixture;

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
