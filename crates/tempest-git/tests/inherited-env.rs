#[allow(
    dead_code,
    reason = "the main integration binary uses additional fixture methods"
)]
mod support;

use std::{env, fs, process::Command};

use support::Fixture;
use tempest_git::Entry;

#[test]
fn inherited_git_dir_cannot_redirect_the_repository() {
    // Only this child test process inherits GIT_DIR. The harness and other
    // tests never have their process-wide environment mutated.
    const CHILD: &str = "TEMPEST_TEST_INHERITED_GIT_DIR";
    if env::var_os(CHILD).is_some() {
        let intended = Fixture::new();
        fs::write(intended.root.join("intended-only"), "file").unwrap();
        let repo = intended.open(&intended.root);
        assert_eq!(repo.worktree(), intended.root);
        assert_eq!(
            repo.status().unwrap().entries,
            [Entry::Untracked {
                path: "intended-only".into()
            }]
        );
        return;
    }

    let other = Fixture::new();
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "inherited_git_dir_cannot_redirect_the_repository",
        ])
        .env(CHILD, "1")
        .env("GIT_DIR", other.root.join(".git"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
