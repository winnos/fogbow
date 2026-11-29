//! Document symbol kinds from the pinned project-local TypeScript server.

use std::{fs, path::Path, time::Duration};

use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::{
    lsp::{Answer, Command, Environment, Event, Query, Session},
    outline::OutlineData,
    structure::{Options, Structure},
    symbols::glyph,
};
use tokio::sync::oneshot;

#[test]
fn the_pinned_server_reports_navigation_symbol_kinds() {
    let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    let modules = sample.join("node_modules");
    assert!(
        modules.join(".bin/typescript-language-server").is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let source = fs::read_to_string(sample.join("src/navigation/outline.ts")).unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    std::os::unix::fs::symlink(modules, root.join("node_modules")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let path = root.join("outline.ts");
    fs::write(&path, &source).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let buffer = Buffer::new(&source);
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
            assert!(connection.capabilities.document_symbol);

            let (reply, incoming) = oneshot::channel();
            session.send(Command::Request {
                key: Some(key),
                version: 1,
                generation: connection.generation,
                query: Query::DocumentSymbols,
                reply,
            });
            let answer = tokio::time::timeout(Duration::from_secs(15), incoming)
                .await
                .expect("pinned document symbol request timed out")
                .unwrap()
                .unwrap();
            session.shutdown().await;
            let Answer::DocumentSymbols { nodes, truncated } = answer else {
                panic!("unexpected pinned document symbol response: {answer:?}");
            };
            assert!(!truncated);
            for (name, kind, icon) in [
                ("NavigationLedger", 5, "class"),
                ("ledgerBalance", 7, "property"),
                ("creditLedger", 6, "method"),
                ("currentBalance", 6, "method"),
                ("NavigationReceipt", 11, "interface"),
                ("receiptAmount", 7, "property"),
                ("LedgerEntryId", 13, "variable"),
                ("LedgerDisposition", 10, "enum"),
                ("Credited", 14, "constant"),
                ("ledgerStart", 14, "constant"),
                ("ledgerTotal", 12, "function"),
            ] {
                let node = nodes
                    .iter()
                    .find(|node| node.name == name)
                    .unwrap_or_else(|| panic!("no document symbol named {name} in {nodes:?}"));
                assert_eq!(node.kind, kind, "{name}");
                assert_eq!(
                    glyph(node.kind).0,
                    format!("icons/symbol-{icon}.svg"),
                    "{name}"
                );
            }
            let mut structure = Structure::default();
            structure.adopt(
                Structure::build(
                    &OutlineData::new(nodes, truncated),
                    Options {
                        show_fields: false,
                        ..Options::default()
                    },
                    None,
                ),
                false,
            );
            let tree = structure.visible();
            let names: Vec<_> = tree
                .rows()
                .iter()
                .map(|row| tree.get(&row.key).unwrap().name.as_str())
                .collect();
            for name in ["ledgerBalance", "receiptAmount"] {
                assert!(!names.contains(&name));
            }
            for name in ["creditLedger", "currentBalance", "Credited", "ledgerStart"] {
                assert!(names.contains(&name));
            }
        });
}
