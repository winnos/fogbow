//! Code style contracts of the pinned project-local TypeScript server.
use std::{fs, path::Path, sync::Arc, time::Duration};

use tempest_lsp::{
    completion::Trigger,
    configuration::{ImportPath, Quote, Semicolons, Style},
    lifecycle::State,
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;
use tempest_ui::state::lsp::{
    Additional, Answer, Command, Environment, Event, ItemIdentity, Query, Session,
};
use tokio::sync::oneshot;

#[test]
fn preferences_in_the_inlay_section_reach_auto_import_on_the_pinned_server() {
    const SOURCE: &str = "export type Result = StylePro\n";
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let modules = sample.join("node_modules").canonicalize().unwrap();
    assert!(
        modules.join(".bin/typescript-language-server").is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let log = root.join("lsp.jsonl");
    std::os::unix::fs::symlink(modules, root.join("node_modules")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[]},"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    fs::write(
        root.join("style-probe.ts"),
        "export class StyleProbeType {}\n",
    )
    .unwrap();
    let path = root.join("consumer.ts");
    fs::write(&path, SOURCE).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let environment = Environment {
        log: Some(log.clone()),
        ..Environment::default()
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start(root, true, environment);
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: Buffer::new(SOURCE),
                version: 1,
            });
            let outcome = tokio::time::timeout(Duration::from_secs(30), async {
                let mut ready = None;
                let connection = loop {
                    match events.recv().await.unwrap() {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => ready = Some(connection),
                        Event::State {
                            state: State::Stopped(reason) | State::NotFound(reason),
                            ..
                        }
                        | Event::Error(reason) => return Err(reason),
                        Event::Diagnostics {
                            key: ref published, ..
                        } if published == &key => {
                            break ready.take().expect("diagnostics before Ready");
                        }
                        _ => {}
                    }
                };
                session.send(Command::Style {
                    key: key.clone(),
                    style: Arc::new(Style {
                        indent_size: 2,
                        tab_size: 2,
                        insert_spaces: true,
                        semicolons: Semicolons::Insert,
                        quote: Quote::Single,
                        space_inside_braces: true,
                        space_inside_brackets: false,
                        type_only_imports: true,
                        import_path: ImportPath::Relative,
                    }),
                });
                let request = |query| {
                    let (reply, incoming) = oneshot::channel();
                    session.send(Command::Request {
                        key: Some(key.clone()),
                        version: 1,
                        generation: connection.generation,
                        query,
                        reply,
                    });
                    async { incoming.await.unwrap().map_err(|error| error.to_string()) }
                };
                let answer = request(Query::Completion {
                    byte: SOURCE.trim_end().len(),
                    trigger: Trigger::Invoked,
                })
                .await?;
                let Answer::Completion(completion) = answer else {
                    return Err(format!("expected completion, got {answer:?}"));
                };
                let Some(item) = completion
                    .items
                    .into_iter()
                    .find(|item| item.payload.label == "StyleProbeType")
                else {
                    return Err("auto-import completion was absent".into());
                };
                let answer = request(Query::Resolve {
                    raw: item.payload.raw,
                    identity: ItemIdentity { list: 0, index: 0 },
                })
                .await?;
                let Answer::Resolved(resolved) = answer else {
                    return Err(format!("expected resolved completion, got {answer:?}"));
                };
                Ok(resolved.additional)
            })
            .await;
            session.shutdown().await;
            let expected = Additional::Valid(vec![(
                0..0,
                "import type { StyleProbeType } from './style-probe';\n\n".into(),
            )]);
            if !matches!(&outcome, Ok(Ok(actual)) if actual == &expected) {
                let trace = fs::read_to_string(log).unwrap_or_default();
                panic!("expected {expected:?}, got {outcome:?}\n{trace}");
            }
            println!("resolved additional edit: {expected:?}");
        });
}
