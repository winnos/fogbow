//! Real version notification from the pinned TypeScript language server.
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};
use tempest_lsp::lifecycle::State;
use tempest_ui::state::lsp::{Environment, Event, Session};

#[path = "support/process_groups.rs"]
mod process_groups;
use process_groups::{assert_process_groups_stopped, recorded_pids};

fn pinned_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}

fn launcher() -> PathBuf {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            let launcher = directory.path().join("typescript-language-server");
            fs::write(
                &launcher,
                r#"#!/bin/sh
set -eu
if [ "$1" = --warm-launcher ]; then exit 0; fi
: > "./launches/$$.pid"
if [ -f ./fail-initialize ]; then exit 19; fi
exec ./real-server "$@"
"#,
            )
            .unwrap();
            fs::set_permissions(&launcher, fs::Permissions::from_mode(0o500)).unwrap();
            let status = Command::new(launcher)
                .arg("--warm-launcher")
                .status()
                .unwrap();
            assert!(status.success());
            directory
        })
        .path()
        .join("typescript-language-server")
}

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new(fail: bool) -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        let root = fixture.0.path();
        let pinned = pinned_fixture();
        let server = pinned.join("node_modules/.bin/typescript-language-server");
        assert!(server.is_file(), "Run fixtures/ts-sample/prepare.sh first");
        fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
        fs::create_dir(root.join("launches")).unwrap();
        symlink(server, root.join("real-server")).unwrap();
        symlink(
            launcher(),
            root.join("node_modules/.bin/typescript-language-server"),
        )
        .unwrap();
        if fail {
            fs::write(root.join("fail-initialize"), "").unwrap();
        }
        fixture
    }

    fn recorded_pids(&self) -> Vec<libc::pid_t> {
        recorded_pids(&self.0.path().join("launches"))
    }
}

type Version = Result<(String, String), String>;

fn run(fixture: &Fixture) -> (Version, Vec<libc::pid_t>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                fixture.0.path().canonicalize().unwrap(),
                true,
                Environment {
                    log: None,
                    ..Environment::default()
                },
                Some(pinned_fixture().join("node_modules/typescript/lib")),
            );
            let mut ready = false;
            let mut reported = None;
            let result = tokio::time::timeout(Duration::from_secs(15), async {
                while let Some(event) = events.recv().await {
                    match event {
                        Event::State {
                            connection: Some(_),
                            ..
                        } => ready = true,
                        Event::TypeScriptVersion {
                            version, source, ..
                        } => {
                            reported = Some((version, source));
                        }
                        Event::State {
                            state: State::NotFound(error) | State::Stopped(error),
                            ..
                        }
                        | Event::Error(error) => return Err(error),
                        _ => (),
                    }
                    if ready && reported.is_some() {
                        return Ok(());
                    }
                }
                Err("version stream closed".into())
            })
            .await;
            session.shutdown().await;
            let pids = fixture.recorded_pids();
            assert_process_groups_stopped(&pids);
            let outcome = result
                .map_err(|error| error.to_string())
                .and_then(|result| result)
                .map(|()| reported.expect("version event"));
            (outcome, pids)
        })
}

#[test]
fn the_pinned_server_reports_the_selected_typescript_version() {
    let fixture = Fixture::new(false);
    let package = fs::read(pinned_fixture().join("node_modules/typescript/package.json")).unwrap();
    let package: serde_json::Value = serde_json::from_slice(&package).unwrap();
    let (outcome, checked) = run(&fixture);
    assert!(
        !checked.is_empty(),
        "the fixture did not record a server launch"
    );
    let (version, source) = outcome.unwrap();
    eprintln!("TypeScript {version} (source: {source})");
    assert_eq!(version, package["version"]);
    assert_eq!(source, "user-setting");
}

#[test]
fn failed_handshakes_are_still_counted_for_process_cleanup() {
    let fixture = Fixture::new(true);
    let (outcome, checked) = run(&fixture);
    assert!(outcome.is_err(), "the handshake should fail");
    let launched = fixture.recorded_pids();
    assert_eq!(
        launched.len(),
        2,
        "the fixture should launch and retry: {outcome:?}"
    );
    assert_eq!(
        checked, launched,
        "startup failures escaped the cleanup check"
    );
}
