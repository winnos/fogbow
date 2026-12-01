//! Generate refactor contracts against the pinned project-local TypeScript server.
#[path = "support/pinned_typescript.rs"]
mod pinned_typescript;
#[path = "support/process_groups.rs"]
mod process_groups;

use std::{fs, panic::AssertUnwindSafe, path::Path, time::Duration};

use futures::FutureExt;
use tempest_lsp::lifecycle::{Connection, State};
use tempest_project::{DocumentKey, open_file};
use tempest_syntax::{SyntaxState, class_shape::class_at, language_for_path};
use tempest_ui::state::{
    documents::Documents,
    generate::{AccessorTarget, Checklist, Command as Generate, accessor_plan},
    lsp::{Answer, Command, Environment, Event, Query, Session},
    refactor::{Application, Direction, Sources, WorkspaceHistory},
};
use tokio::sync::oneshot;

struct Client<'a> {
    session: &'a Session,
    connection: Connection,
    key: &'a DocumentKey,
    version: u64,
    root: &'a Path,
}

impl Client<'_> {
    async fn request(&self, query: Query) -> Result<Answer, String> {
        let (reply, incoming) = oneshot::channel();
        self.session.send(Command::Request {
            key: Some(self.key.clone()),
            version: self.version,
            generation: self.connection.generation,
            query,
            reply,
        });
        incoming
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }
}

fn with_typescript(source: &str, exercise: impl AsyncFnOnce(&Client<'_>, Documents)) {
    let fixture = pinned_typescript::Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    let log = root.join("lsp.jsonl");
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[],"strict":true},"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let path = root.join("account.ts");
    fs::write(&path, source).unwrap();
    let mut documents = Documents::default();
    let open = documents.request_open(path.clone(), None).unwrap();
    documents.complete_open(open.id, Ok(open_file(&path).unwrap()));
    let doc = documents.active().unwrap();
    let key = doc.key().unwrap().clone();
    let version = doc.version;
    let buffer = doc.buffer.as_ref().unwrap().snapshot();
    let tsdk = pinned_typescript::pinned_fixture().join("node_modules/typescript/lib");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                root.clone(),
                true,
                Environment {
                    log: Some(log.clone()),
                    ..Environment::default()
                },
                Some(tsdk),
            );
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer,
                version,
            });
            let result = AssertUnwindSafe(tokio::time::timeout(Duration::from_secs(60), async {
                let mut ready = None;
                let connection = loop {
                    match events.recv().await.expect("server session ended") {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => ready = Some(connection),
                        Event::State {
                            state: State::Stopped(reason) | State::NotFound(reason),
                            ..
                        }
                        | Event::Error(reason) => panic!("{reason}"),
                        Event::Diagnostics { key: published, .. } if published == key => {
                            break ready.expect("diagnostics before Ready");
                        }
                        _ => {}
                    }
                };
                let pid = connection.process_id as libc::pid_t;
                exercise(
                    &Client {
                        session: &session,
                        connection,
                        key: &key,
                        version,
                        root: &root,
                    },
                    documents,
                )
                .await;
                pid
            }))
            .catch_unwind()
            .await;
            session.shutdown().await;
            let pids = fixture.recorded_pids();
            process_groups::assert_process_groups_stopped(&pids);
            if !matches!(result, Ok(Ok(_))) {
                eprintln!("{}", fs::read_to_string(log).unwrap_or_default());
            }
            let pid = result
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                .expect("pinned Generate requests timed out");
            assert_eq!(pids, [pid], "the warm launcher ran once");
        });
}

#[test]
fn accessors_for_adjacent_fields_use_one_workspace_plan_and_undo() {
    const SOURCE: &str = include_str!("../../../fixtures/ts-sample/src/refactor-gen/account.ts");
    with_typescript(SOURCE, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
        let class = class_at(&syntax.snapshot(), buffer, SOURCE.find("Account").unwrap()).unwrap();
        let checklist = Checklist::new(Generate::Accessors, &class, true);
        let fields = checklist
            .selected()
            .map(|index| class.members[index].name.as_ref().unwrap().range.clone())
            .collect::<Vec<_>>();
        assert_eq!(fields.len(), 2);
        let sources = Sources::capture(&documents, |_| None);
        let plan = accessor_plan(
            AccessorTarget {
                key: client.key,
                version: client.version,
                encoding: client.connection.encoding,
                sources: &sources,
                root: client.root,
            },
            &fields,
            async |query| client.request(query).await,
        )
        .await
        .unwrap();
        assert!(plan.conflicts.is_empty());
        assert_eq!(plan.files.len(), 1);
        assert!(plan.ops.is_empty());

        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let text = documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        assert!(
            text.contains("get balance()") && text.contains("set balance("),
            "{text}"
        );
        assert!(
            text.contains("get name()") && !text.contains("set name("),
            "{text}"
        );
        let doc = documents.active().unwrap();
        let syntax = SyntaxState::new(
            language_for_path(&doc.path).unwrap(),
            doc.buffer.as_ref().unwrap(),
        )
        .unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{text}");
        assert!(
            history
                .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            SOURCE
        );
        assert_eq!(fs::read_to_string(client.key.path()).unwrap(), SOURCE);
    });
}
