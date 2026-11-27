//! Formatting contracts of the pinned project-local TypeScript server.
use std::{fs, ops::Range as ByteRange, path::Path, time::Duration};

use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Answer, Command, Environment, Event, Query, Session};
use tokio::sync::oneshot;

const SOURCE: &str = "if(true){\n    let x={a:1,b:2};   \n    let y={a:1,b:2};\n}";

#[test]
fn the_pinned_server_formats_a_file_and_a_range() {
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
    let buffer = Buffer::new(SOURCE);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start(root, true, Environment::default());
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: buffer.snapshot(),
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
            assert!(connection.capabilities.formatting && connection.capabilities.range_formatting);

            let options = tempest_lsp::formatting::FormattingOptions {
                tab_size: 2,
                insert_spaces: true,
                trim_trailing_whitespace: Some(true),
                insert_final_newline: Some(true),
                trim_final_newlines: Some(true),
                ..Default::default()
            };
            let request = |range| {
                let (reply, incoming) = oneshot::channel();
                session.send(Command::Request {
                    key: Some(key.clone()),
                    version: 1,
                    generation: connection.generation,
                    query: Query::Formatting { range, options },
                    reply,
                });
                async {
                    let answer = tokio::time::timeout(Duration::from_secs(15), incoming)
                        .await
                        .expect("pinned formatting request timed out")
                        .unwrap()
                        .unwrap();
                    match answer {
                        Answer::TextEdits(edits) => edits,
                        other => panic!("unexpected pinned formatting response: {other:?}"),
                    }
                }
            };

            let whole = request(None).await;
            let row = buffer.line_to_byte(1);
            assert!(
                whole
                    .iter()
                    .any(|edit| edit.range == (row..row + 4) && edit.text() == "  ")
            );
            assert!(
                whole
                    .iter()
                    .any(|edit| edit.range == (row + 20..row + 23) && edit.text().is_empty())
            );
            assert!(!whole.iter().any(|edit| edit.text().ends_with('\n')));
            let selection: ByteRange<usize> = row + 10..row + 16;
            let range = request(Some(selection.clone())).await;
            assert!(
                range
                    .iter()
                    .any(|edit| selection.contains(&edit.range.start))
            );
            assert!(range.iter().any(|edit| edit.range.start < selection.start));
            session.shutdown().await;
        });
}
