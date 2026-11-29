//! Inlay hint configuration contract of the pinned project-local TypeScript server.
use std::{fs, path::Path, time::Duration};

use tempest_lsp::inlay_hints::{Kind, Preferences};
use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Answer, Command, Environment, Event, Query, Session};
use tokio::sync::oneshot;

#[path = "support/lsp_trace.rs"]
mod lsp_trace;

const SOURCE: &str = "function wait(timeout: number) { return String(timeout); }\n\
const duration = wait(500);\n\
enum Mode { Fast, Slow }\n";

#[test]
fn the_pinned_server_returns_hints_only_after_they_are_configured_on() {
    let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    let modules = sample.join("node_modules");
    assert!(
        modules.join(".bin/typescript-language-server").is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    std::os::unix::fs::symlink(modules, root.join("node_modules")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let path = root.join("probe.ts");
    fs::write(&path, SOURCE).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let trace = root.join("lsp-trace.jsonl");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let environment = Environment {
                log: Some(trace.clone()),
                ..Environment::default()
            };
            let (session, mut events) = Session::start(root, true, environment);
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: Buffer::new(SOURCE),
                version: 1,
            });
            let connection = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    match events.recv().await.unwrap() {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => break connection,
                        Event::Error(error) => panic!("{error}"),
                        _ => (),
                    }
                }
            })
            .await
            .expect("pinned server did not initialize");

            assert!(connection.capabilities.inlay_hint, "(a) missing inlayHintProvider");
            let request = |phase| {
                let (reply, incoming) = oneshot::channel();
                session.send(Command::Request {
                    key: Some(key.clone()),
                    version: 1,
                    generation: connection.generation,
                    query: Query::InlayHints { range: 0..SOURCE.len() },
                    reply,
                });
                async move {
                    let answer = tokio::time::timeout(Duration::from_secs(15), incoming)
                        .await
                        .unwrap_or_else(|error| panic!("{phase} timed out: {error}"))
                        .unwrap()
                        .unwrap_or_else(|error| panic!("{phase} request failed: {error}"));
                    match answer {
                        Answer::InlayHints(hints) => hints,
                        other => panic!("{phase} unexpected inlay hint response: {other:?}"),
                    }
                }
            };

            let initial = request("(b)").await;
            assert!(initial.is_empty(), "(b) handshake returned hints: {initial:?}");
            session.send(Command::Configure(Preferences {
                parameter_names: true,
                variable_types: true,
                return_types: true,
                enum_values: true,
            }));
            let enabled = request("(c)").await;
            print_refresh(&trace, "enabled");
            for (kind, anchor, description) in [
                (Kind::Parameter, SOURCE.find("500").unwrap(), "literal argument"),
                (Kind::Type, SOURCE.find("duration").unwrap() + "duration".len(), "const name"),
                (Kind::Type, SOURCE.find(") {").unwrap() + 1, "function return"),
                (Kind::Other, SOURCE.find("Fast").unwrap() + "Fast".len(), "enum member"),
            ] {
                assert!(
                    enabled.iter().any(|hint| hint.kind == kind && hint.byte == anchor),
                    "(c) missing {kind:?} hint for {description} at byte {anchor}, received {enabled:?}"
                );
            }
            session.send(Command::Configure(Preferences::default()));
            let disabled = request("(d)").await;
            print_refresh(&trace, "disabled");
            session.shutdown().await;
            assert!(disabled.is_empty(), "(d) disabling returned hints: {disabled:?}");
        });
}

fn print_refresh(trace: &Path, phase: &str) {
    let records: Vec<_> = lsp_trace::complete_records(&fs::read(trace).unwrap()).collect();
    let sent = records
        .iter()
        .rev()
        .take_while(|row| {
            row["direction"] != "Sent"
                || row["message"]["method"] != "workspace/didChangeConfiguration"
        })
        .any(|row| {
            row["direction"] == "Received"
                && row["message"]["method"] == "workspace/inlayHint/refresh"
        });
    println!(
        "workspace/inlayHint/refresh after configuration {phase} (through the hint reply): {sent}"
    );
}
