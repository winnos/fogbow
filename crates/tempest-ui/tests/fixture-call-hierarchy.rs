//! Call hierarchy on the pinned project-local TypeScript server.
use std::{fs, path::Path, time::Duration};

use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Answer, CallDirection, Command, Environment, Event, Query, Session};
use tokio::sync::oneshot;

const CALLER: &str =
    "import { callee } from './callee';\nexport function caller() {\n    return callee();\n}\n";
const CALLEE: &str = "export function callee() { return 1; }\n";

#[test]
fn the_pinned_server_prepares_and_follows_calls_across_files() {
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
    let caller = root.join("caller.ts");
    let callee = root.join("callee.ts");
    fs::write(&caller, CALLER).unwrap();
    fs::write(&callee, CALLEE).unwrap();
    let caller = DocumentKey::new(caller).unwrap();
    let callee = DocumentKey::new(callee).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start(root, true, Environment::default());
            for (key, source) in [(&caller, CALLER), (&callee, CALLEE)] {
                session.send(Command::Open {
                    key: key.clone(),
                    language: "typescript".into(),
                    buffer: Buffer::new(source),
                    version: 1,
                });
            }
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
            assert!(connection.capabilities.call_hierarchy);

            let request = |key: Option<DocumentKey>, query| {
                let (reply, incoming) = oneshot::channel();
                session.send(Command::Request {
                    version: u64::from(key.is_some()),
                    key,
                    generation: connection.generation,
                    query,
                    reply,
                });
                async {
                    tokio::time::timeout(Duration::from_secs(15), incoming)
                        .await
                        .expect("pinned call hierarchy request timed out")
                        .unwrap()
                        .unwrap()
                }
            };
            let answer = request(
                Some(caller.clone()),
                Query::PrepareCallHierarchy {
                    byte: CALLER.find("caller()").unwrap(),
                },
            )
            .await;
            let Answer::CallHierarchyItems { items, .. } = answer else {
                panic!("unexpected prepare response: {answer:?}");
            };
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].name, "caller");
            assert_eq!(items[0].key, caller);
            let answer = request(
                None,
                Query::CallHierarchyCalls {
                    item: items[0].raw.clone(),
                    direction: CallDirection::Outgoing,
                },
            )
            .await;
            let Answer::CallHierarchyCalls { calls, .. } = answer else {
                panic!("unexpected outgoing response: {answer:?}");
            };
            let outgoing = calls
                .iter()
                .find(|call| call.item.key == callee && call.item.name == "callee")
                .unwrap_or_else(|| panic!("missing outgoing call to callee.ts: {calls:?}"));
            let call_line = CALLER
                .lines()
                .position(|line| line.contains("return callee()"))
                .unwrap();
            assert!(
                outgoing
                    .from_ranges
                    .iter()
                    .any(|range| range.start.line == call_line)
            );
            let answer = request(
                None,
                Query::CallHierarchyCalls {
                    item: outgoing.item.raw.clone(),
                    direction: CallDirection::Incoming,
                },
            )
            .await;
            session.shutdown().await;
            let Answer::CallHierarchyCalls { calls, .. } = answer else {
                panic!("unexpected incoming response: {answer:?}");
            };
            assert!(
                calls
                    .iter()
                    .any(|call| call.item.key == caller && call.item.name == "caller"),
                "missing incoming call from caller.ts: {calls:?}"
            );
        });
}
