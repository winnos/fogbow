//! Real version notification from the pinned TypeScript language server.
#![cfg(unix)]
use std::{fs, time::Duration};
use tempest_lsp::lifecycle::State;
use tempest_ui::state::lsp::{Environment, Event, Session};

#[path = "support/process_groups.rs"]
mod process_groups;
use process_groups::assert_process_groups_stopped;

#[path = "support/pinned_typescript.rs"]
mod pinned_typescript;
use pinned_typescript::{Fixture, pinned_fixture};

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
