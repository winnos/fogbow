//! Real version notification from the pinned TypeScript language server.
use std::{path::Path, time::Duration};
use tempest_lsp::lifecycle::State;
use tempest_ui::state::lsp::{Environment, Event, Session};

#[test]
fn the_pinned_server_reports_the_selected_typescript_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    assert!(
        root.join("node_modules/.bin/typescript-language-server")
            .is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let package = std::fs::read(root.join("node_modules/typescript/package.json")).unwrap();
    let package: serde_json::Value = serde_json::from_slice(&package).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                root,
                true,
                Environment::default(),
                Some("node_modules/typescript/lib".into()),
            );
            let mut pids = Vec::new();
            let mut reported = None;
            let result = tokio::time::timeout(Duration::from_secs(15), async {
                while let Some(event) = events.recv().await {
                    match event {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => {
                            pids.push(connection.process_id);
                        }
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
                    if !pids.is_empty() && reported.is_some() {
                        return Ok(());
                    }
                }
                Err("version stream closed".into())
            })
            .await;
            session.shutdown().await;
            #[cfg(unix)]
            for pid in pids {
                tokio::time::timeout(Duration::from_secs(5), async {
                    // The launcher owns a process group, including every tsserver child.
                    while unsafe { libc::killpg(pid as libc::pid_t, 0) } == 0 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("language server process group survived shutdown");
            }
            result.expect("version notification timed out").unwrap();
            let (version, source) = reported.unwrap();
            eprintln!("TypeScript {version} (source: {source})");
            assert_eq!(version, package["version"]);
            assert_eq!(source, "user-setting");
        });
}
