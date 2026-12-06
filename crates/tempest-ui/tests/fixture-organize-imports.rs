//! Organize Imports probe of the pinned project-local TypeScript server.
use std::{path::Path, time::Duration};

use tempest_lsp::{
    code_action::{Delivered, EditSource, Purpose, Trigger},
    sync::path_to_uri,
    workspace_edit::Operation,
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{Answer, Command, Environment, Event, Query, Session};
use tokio::sync::oneshot;

const FIXTURE: &str = "src/quality/unsorted-imports.ts";
const SOURCE: &str = include_str!("../../../fixtures/ts-sample/src/quality/unsorted-imports.ts");

#[test]
fn the_pinned_server_returns_an_inline_organize_imports_edit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    assert!(
        root.join("node_modules/.bin/typescript-language-server")
            .is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let path = root.join(FIXTURE);
    let uri = path_to_uri(&path).unwrap();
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
            let request = |query| {
                let (reply, incoming) = oneshot::channel();
                session.send(Command::Request {
                    key: Some(key.clone()),
                    version: 1,
                    generation: connection.generation,
                    query,
                    reply,
                });
                async {
                    tokio::time::timeout(Duration::from_secs(15), incoming)
                        .await
                        .expect("pinned organize imports request timed out")
                        .unwrap()
                        .unwrap()
                }
            };
            for (filter, kind) in [
                (
                    "source.removeUnusedImports.ts",
                    "source.removeUnusedImports.ts",
                ),
                ("source.organizeImports", "source.organizeImports.ts"),
            ] {
                assert!(
                    connection
                        .capabilities
                        .code_action_kinds
                        .iter()
                        .any(|item| item == kind)
                );
                let result = request(Query::CodeActions {
                    range: 0..SOURCE.len(),
                    only: vec![filter.into()],
                    trigger: Trigger::Invoked,
                })
                .await;
                let Answer::CodeActions(actions) = result else {
                    panic!("expected code actions, received {result:?}");
                };
                let action = actions
                    .into_iter()
                    .find(|action| action.kind.as_deref() == Some(kind))
                    .unwrap_or_else(|| panic!("no action for {kind}"));
                assert!(action.edit.is_some(), "{kind} has no inline edit");
                assert!(action.command.is_none(), "{kind} attached a command");
                let received = request(Query::Deliver {
                    action,
                    purpose: Purpose::Apply,
                })
                .await;
                let Answer::Delivered(delivered) = received else {
                    panic!("expected delivery, received {received:?}");
                };
                let (edit, source) = match delivered {
                    Delivered::Edit {
                        edit,
                        source,
                        rename,
                        client_followup,
                    } => {
                        assert_eq!(rename, None);
                        assert_eq!(client_followup, None);
                        (edit, source)
                    }
                    Delivered::Held => panic!("{kind} was held"),
                    Delivered::EditThenCommand { .. } => panic!("{kind} attached a follow-up"),
                    Delivered::PreviewUnavailable => panic!("{kind} was unavailable"),
                };
                assert_eq!(source, EditSource::Inline);
                assert_eq!(edit.operations.len(), 1);
                match &edit.operations[0] {
                    Operation::Edit {
                        uri: target, edits, ..
                    } => {
                        assert_eq!(target, &uri);
                        assert!(!edits.is_empty());
                    }
                    Operation::Create { .. }
                    | Operation::Rename { .. }
                    | Operation::Delete { .. }
                    | Operation::AnnotatedResource { .. } => {
                        panic!("{kind} returned a resource operation")
                    }
                }
            }
            session.shutdown().await;
        });
}
