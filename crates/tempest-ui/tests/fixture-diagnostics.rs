//! Requires only the exact-pinned, project-local fixture installation.
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tempest_ui::state::lsp::{Command, Environment, Event, Session};
const PREFIX_BYTES: usize = 1253;
const PREFIX_SHA: &str = "2158551855d6909c32f6ccaafca586101a2c2712ed864bb40f425f143aa243e3";
#[test]
fn fixture_keeps_the_exact_mock_prefix() {
    let source = include_bytes!("../../../fixtures/ts-sample/src/session/store.ts");
    assert_eq!(
        format!("{:x}", Sha256::digest(&source[..PREFIX_BYTES])),
        PREFIX_SHA
    );
    assert_eq!(
        &source[PREFIX_BYTES..],
        b"\n        removed++;\n      }\n    }\n    return removed;\n  }\n}\n"
    );
}
fn copy_fixture(source: &Path, destination: &Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if ["node_modules", "perf", "stress"]
            .iter()
            .any(|skip| name == *skip)
        {
            continue;
        }
        let target = destination.join(name);
        if entry.file_type().unwrap().is_dir() {
            copy_fixture(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
#[test]
fn real_server_reports_exactly_the_two_designed_fixture_diagnostics() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    assert!(
        source
            .join("node_modules/.bin/typescript-language-server")
            .is_file(),
        "Run fixtures/ts-sample/prepare.sh (project-local install) first"
    );
    let temp = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let root = temp.path().join("ts-sample");
    copy_fixture(&source, &root);
    std::os::unix::fs::symlink(
        source.join("node_modules").canonicalize().unwrap(),
        root.join("node_modules"),
    )
    .unwrap();
    let opened = tempest_project::open_file(root.join("src/session/store.ts")).unwrap();
    let key = opened.disk.key().clone();
    let environment = Environment {
        log: Some(temp.path().join("trace.jsonl")),
        memory_mb: 768,
        ..Default::default()
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut rx) = Session::start(root, true, environment);
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: opened.buffer,
                version: 0,
            });
            let diagnostics = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    match rx.recv().await.expect("real session ended") {
                        Event::Diagnostics {
                            batch,
                            key: received,
                            local,
                            ..
                        } if !batch.diagnostics.is_empty() => {
                            assert_eq!(received, key);
                            assert_eq!(local, 0);
                            break batch.diagnostics;
                        }
                        Event::Error(error) => panic!("{error}"),
                        _ => (),
                    }
                }
            })
            .await;
            session.shutdown().await;
            let diagnostics = diagnostics.expect("real fixture diagnostics timed out");
            let mut actual: Vec<_> = diagnostics
                .iter()
                .map(|d| {
                    (
                        d.code.as_ref().unwrap().as_i64().unwrap(),
                        d.range.start.line + 1,
                        d.severity,
                    )
                })
                .collect();
            actual.sort();
            println!("real fixture diagnostics: {actual:?}");
            assert_eq!(actual, [(2322, 22, Some(1)), (6133, 6, Some(1))]);
            assert!(
                diagnostics
                    .iter()
                    .all(|d| d.source.as_deref() == Some("typescript") && !d.message.is_empty())
            );
        });
}
