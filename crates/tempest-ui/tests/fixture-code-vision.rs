//! Code vision query contracts of the pinned TypeScript bridge.
use std::{fs, path::Path, time::Duration};
use tempest_lsp::locations::Kind;
use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Answer, Command, Environment, Event, Query, Session};

const DECLARATIONS: &str = include_str!("../../../fixtures/ts-sample/src/nav-workbench/vision.ts");
const USAGE: &str = include_str!("../../../fixtures/ts-sample/src/nav-workbench/vision-usage.ts");

#[test]
fn code_vision_type_alias_kind_and_project_counts_from_the_pinned_bridge() {
    let modules = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample/node_modules")
        .canonicalize()
        .expect("Run fixtures/ts-sample/prepare.sh first");
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    std::os::unix::fs::symlink(modules, root.join("node_modules")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[]}}"#,
    )
    .unwrap();
    let path = root.join("vision.ts");
    let usage_path = root.join("vision-usage.ts");
    fs::write(&path, DECLARATIONS).unwrap();
    fs::write(&usage_path, USAGE).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let usage_key = DocumentKey::new(&usage_path).unwrap();

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start(root, true, Environment::default());
            for (key, text) in [(&key, DECLARATIONS), (&usage_key, USAGE)] {
                session.send(Command::Open {
                    key: key.clone(),
                    language: "typescript".into(),
                    buffer: Buffer::new(text),
                    version: 1,
                });
            }
            let result = tokio::time::timeout(Duration::from_secs(30), async {
                let mut ready = None;
                let connection = loop {
                    match events.recv().await.expect("language server events") {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => ready = Some(connection),
                        Event::Diagnostics { key, .. } if key == usage_key => {
                            break ready.expect("diagnostics before the server connected");
                        }
                        Event::Error(error) => return Err(error),
                        _ => {}
                    }
                };
                let request = |query| {
                    let (reply, incoming) = tokio::sync::oneshot::channel();
                    session.send(Command::Request {
                        key: Some(key.clone()),
                        version: 1,
                        generation: connection.generation,
                        query,
                        reply,
                    });
                    async { incoming.await.unwrap().map_err(|error| error.to_string()) }
                };
                let Answer::DocumentSymbols { nodes, .. } = request(Query::DocumentSymbols).await?
                else {
                    return Err("expected document symbols".into());
                };
                let alias = nodes
                    .iter()
                    .find(|node| node.name == "Greeting")
                    .ok_or("missing Greeting alias")?;
                let greeter = nodes
                    .iter()
                    .find(|node| node.name == "Greeter")
                    .ok_or("missing Greeter interface")?;
                let Answer::References {
                    targets, capped, ..
                } = request(Query::References {
                    byte: alias.selection.start,
                })
                .await?
                else {
                    return Err("expected type alias references".into());
                };
                let Answer::References {
                    targets: greeter_usages,
                    ..
                } = request(Query::References {
                    byte: greeter.selection.start,
                })
                .await?
                else {
                    return Err("expected interface references".into());
                };
                let Answer::Locations(implementations) = request(Query::Locations {
                    kind: Kind::Implementation,
                    byte: greeter.selection.start,
                })
                .await?
                else {
                    return Err("expected interface implementations".into());
                };
                Ok((
                    alias.kind,
                    alias.depth,
                    targets,
                    capped,
                    greeter_usages,
                    implementations,
                ))
            })
            .await;
            session.shutdown().await;

            let (kind, depth, targets, capped, greeter_usages, implementations) =
                result.unwrap().unwrap();
            assert_eq!((kind, depth), (13, 0));
            assert!(!capped);
            assert!(targets.iter().any(|target| target.key == usage_key));
            assert!(greeter_usages.len() > 1);
            for implementation in ["export class FriendlyGreeter", "export class FormalGreeter"] {
                let line = DECLARATIONS
                    .lines()
                    .position(|line| line.starts_with(implementation))
                    .unwrap();
                assert!(
                    implementations
                        .iter()
                        .any(|target| target.key == key && target.position.line == line)
                );
            }
        });
}
