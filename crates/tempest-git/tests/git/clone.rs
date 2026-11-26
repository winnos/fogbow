use std::{fs, path::Path};

use tempest_git::{Cancel, Progress, SyncError, clone};

use crate::support::{Fixture, SleepingHook};

fn source() -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("tracked.txt"), "cloned\n").unwrap();
    fixture.commit_at("initial", 1_735_689_600);
    fixture
}

fn run(fixture: &Fixture, url: &str, destination: &Path) -> Result<(), SyncError> {
    clone(
        url,
        destination,
        &fixture.path_env,
        &mut |_| {},
        &Cancel::new(),
    )
}

#[test]
fn clones_from_a_path_and_from_a_file_url() {
    let fixture = source();
    let path = fixture.root.to_str().unwrap();
    for (name, url) in [
        ("path clone", path.to_owned()),
        ("file clone", format!("file://{path}")),
    ] {
        let destination = fixture.root.with_file_name(name);
        run(&fixture, &url, &destination).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("tracked.txt")).unwrap(),
            "cloned\n"
        );
        assert_eq!(
            fixture.git_text(&["-C", destination.to_str().unwrap(), "rev-parse", "HEAD"]),
            fixture.git_text(&["rev-parse", "HEAD"])
        );
    }
}

#[test]
fn reports_progress_or_messages() {
    let fixture = source();
    let mut events = Vec::new();
    clone(
        &format!("file://{}", fixture.root.display()),
        &fixture.root.with_file_name("clone"),
        &fixture.path_env,
        &mut |event| events.push(event),
        &Cancel::new(),
    )
    .unwrap();
    assert!(events.iter().any(|event| match event {
        Progress::Phase { current, .. } => *current > 0,
        Progress::Message { text, .. } => text.contains("Cloning into"),
    }));
}

#[test]
fn an_existing_empty_directory_is_accepted() {
    let fixture = source();
    let destination = fixture.root.with_file_name("clone");
    fs::create_dir(&destination).unwrap();
    run(&fixture, "repo", &destination).unwrap();
    assert!(destination.join("tracked.txt").is_file());
}

#[test]
fn a_non_empty_destination_is_refused_before_git_starts() {
    let fixture = source();
    let error = run(&fixture, "repo", &fixture.root).unwrap_err();
    assert!(error.to_string().contains("empty directory"));
    assert!(!fixture.marker.exists());
    assert!(fixture.root.join("tracked.txt").is_file());
}

#[test]
fn an_option_like_url_is_refused() {
    let fixture = source();
    let destination = fixture.root.with_file_name("clone");
    for url in ["", "   ", "--help"] {
        let error = run(&fixture, url, &destination).unwrap_err();
        assert!(error.to_string().contains("repository URL or local path"));
        assert!(!fixture.marker.exists());
        assert!(!destination.exists());
    }
}

#[test]
fn a_clone_url_with_a_password_is_refused_before_git_starts() {
    let fixture = source();
    // The launcher records any unexpected spawn and exits without using the network.
    fixture.script("git", ": > git-started\nexit 1");
    let destination = fixture.root.with_file_name("clone");
    let result = run(
        &fixture,
        "https://user:pw@example.invalid/x.git",
        &destination,
    );
    assert!(
        !fixture.marker.exists(),
        "Git started before URL validation"
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("credential helper")
    );
    assert!(!destination.exists());
}

#[test]
fn the_ext_transport_runs_nothing() {
    let fixture = source();
    let destination = fixture.root.with_file_name("clone");
    let marker = fixture.root.with_file_name("ext-ran");
    fixture.git(&["config", "--global", "protocol.ext.allow", "always"]);
    let error = run(
        &fixture,
        &format!("ext::/usr/bin/touch {}", marker.display()),
        &destination,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("transport 'ext' not allowed"),
        "{error}"
    );
    assert!(fixture.marker.exists());
    assert!(!marker.exists());
    assert!(!destination.exists());
}

#[test]
fn a_missing_parent_is_refused() {
    let fixture = source();
    let destination = fixture.root.with_file_name("absent").join("clone");
    let error = run(&fixture, "repo", &destination).unwrap_err();
    assert!(error.to_string().contains("parent"));
    assert!(!fixture.marker.exists());
    assert!(!destination.parent().unwrap().exists());
}

#[test]
fn a_cancelled_token_spawns_nothing_and_creates_nothing() {
    let fixture = source();
    let destination = fixture.root.with_file_name("clone");
    let cancel = Cancel::new();
    cancel.cancel();
    let result = clone(
        "repo",
        &destination,
        &fixture.path_env,
        &mut |_| {},
        &cancel,
    );
    assert!(matches!(result, Err(SyncError::Cancelled)));
    assert!(!fixture.marker.exists());
    assert!(!destination.exists());
}

#[test]
fn cancel_during_a_held_checkout_hook_removes_the_destination() {
    use std::os::unix::fs::MetadataExt as _;

    let fixture = source();
    let template = fixture.root.with_file_name("template");
    let hooks = template.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    fixture.git(&[
        "config",
        "--global",
        "init.templateDir",
        template.to_str().unwrap(),
    ]);
    let hook = SleepingHook::install_in(&hooks, "post-checkout", "");
    let destination = fixture.root.with_file_name("clone");
    for existing in [false, true] {
        let original = existing.then(|| {
            fs::create_dir(&destination).unwrap();
            fs::metadata(&destination).unwrap().ino()
        });
        let cancel = Cancel::new();
        let result = hook.cancel_while_running(&cancel, || {
            clone(
                "repo",
                &destination,
                &fixture.path_env,
                &mut |_| {},
                &cancel,
            )
        });
        assert!(matches!(result, Err(SyncError::Cancelled)), "{result:?}");
        if let Some(inode) = original {
            assert_eq!(fs::metadata(&destination).unwrap().ino(), inode);
            assert!(fs::read_dir(&destination).unwrap().next().is_none());
        } else {
            assert!(!destination.exists());
        }
    }
}

#[test]
fn a_missing_source_reports_gits_message_and_leaves_nothing() {
    let fixture = source();
    let destination = fixture.root.with_file_name("clone");
    let error = run(&fixture, "missing-source", &destination).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("repository 'missing-source' does not exist"),
        "{error}"
    );
    assert!(!destination.exists());
}
