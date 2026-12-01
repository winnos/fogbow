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

#[path = "support/pinned_typescript.rs"]
mod pinned_typescript;
#[path = "support/process_groups.rs"]
mod process_groups;

use futures::FutureExt;
use std::{panic::AssertUnwindSafe, sync::Mutex};
use tempest_lsp::{
    code_action::{Action, Delivered, EditSource, Purpose, Trigger as ActionTrigger},
    formatting::FormattingOptions,
    lifecycle::Connection,
    sync::key_to_uri,
    workspace_edit::{Operation, WorkspaceEdit},
};
use tempest_text::{Change, SelectionSet, Transaction};

const STYLE_A: Style = Style {
    indent_size: 2,
    tab_size: 2,
    insert_spaces: true,
    semicolons: Semicolons::Insert,
    quote: Quote::Single,
    space_inside_braces: true,
    space_inside_brackets: false,
    type_only_imports: true,
    import_path: ImportPath::Relative,
};
const STYLE_B: Style = Style {
    indent_size: 4,
    tab_size: 4,
    insert_spaces: true,
    semicolons: Semicolons::Remove,
    quote: Quote::Double,
    space_inside_braces: false,
    space_inside_brackets: true,
    type_only_imports: false,
    import_path: ImportPath::NonRelative,
};
const IMPORT_A: &str = "import type { StyleProbeType } from './lib/style-probe';";
const IMPORT_B: &str = "import {StyleProbeType} from \"lib/style-probe\"";
static SERVER: Mutex<()> = Mutex::new(());

struct Client<'a> {
    session: &'a Session,
    key: DocumentKey,
    buffer: Buffer,
    connection: Connection,
}

fn with_server(source: &str, diagnostic: Option<u64>, exercise: impl AsyncFnOnce(&Client<'_>)) {
    let _server = SERVER.lock().unwrap_or_else(|error| error.into_inner());
    let fixture = pinned_typescript::Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    let log = root.join("lsp.jsonl");
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[],"baseUrl":"."},"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(
        root.join("lib/style-probe.ts"),
        "export class StyleProbeType {}\n",
    )
    .unwrap();
    let path = root.join("consumer.ts");
    fs::write(&path, source).unwrap();
    let key = DocumentKey::new(&path).unwrap();
    let buffer = Buffer::new(source);
    let typescript = pinned_typescript::pinned_fixture().join("node_modules/typescript");
    let package: serde_json::Value =
        serde_json::from_slice(&fs::read(typescript.join("package.json")).unwrap()).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start_with_tsdk(
                root,
                true,
                Environment {
                    log: Some(log.clone()),
                    ..Environment::default()
                },
                Some(typescript.join("lib")),
            );
            session.send(Command::Open {
                key: key.clone(),
                language: "typescript".into(),
                buffer: buffer.snapshot(),
                version: 1,
            });
            let result = AssertUnwindSafe(tokio::time::timeout(Duration::from_secs(60), async {
                let mut ready = None;
                let mut version = None;
                let mut published_diagnostics = false;
                while ready.is_none() || version.is_none() || !published_diagnostics {
                    match events.recv().await.expect("style session ended") {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => ready = Some(connection),
                        Event::TypeScriptVersion {
                            version: reported, ..
                        } => version = Some(reported),
                        Event::State {
                            state: State::Stopped(reason) | State::NotFound(reason),
                            ..
                        }
                        | Event::Error(reason) => panic!("{reason}"),
                        Event::Diagnostics {
                            key: published,
                            batch,
                            ..
                        } if published == key
                            && diagnostic.is_none_or(|code| {
                                batch.diagnostics.iter().any(|item| {
                                    item.code.as_ref().and_then(serde_json::Value::as_u64)
                                        == Some(code)
                                })
                            }) =>
                        {
                            published_diagnostics = true;
                        }
                        _ => {}
                    }
                }
                assert_eq!(version.as_deref(), package["version"].as_str());
                let connection = ready.unwrap();
                let generation = connection.generation;
                let leader = connection.process_id as libc::pid_t;
                exercise(&Client {
                    session: &session,
                    key,
                    buffer,
                    connection,
                })
                .await;
                (leader, generation)
            }))
            .catch_unwind()
            .await;
            session.shutdown().await;
            let launched = fixture.recorded_pids();
            process_groups::assert_process_groups_stopped(&launched);
            if !matches!(result, Ok(Ok(_))) {
                eprintln!("{}", fs::read_to_string(log).unwrap_or_default());
            }
            let (leader, generation) = result
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                .expect("pinned style requests timed out");
            assert_eq!(launched, [leader], "the warm launcher ran once");
            assert_eq!(generation, 1);
            println!("server generation {generation}, one launch");
        });
}

impl Client<'_> {
    fn style(&self, style: &Style) {
        self.session.send(Command::Style {
            key: self.key.clone(),
            style: Arc::new(style.clone()),
        });
    }

    async fn request(&self, query: Query) -> Answer {
        let (reply, incoming) = oneshot::channel();
        self.session.send(Command::Request {
            key: Some(self.key.clone()),
            version: 1,
            generation: self.connection.generation,
            query,
            reply,
        });
        incoming.await.unwrap().unwrap()
    }

    async fn format(&self, style: &Style) -> String {
        let Answer::TextEdits(changes) = self
            .request(Query::Formatting {
                range: None,
                options: FormattingOptions {
                    tab_size: style.tab_size as usize,
                    indent_size: Some(style.indent_size as usize),
                    insert_spaces: style.insert_spaces,
                    ..FormattingOptions::default()
                },
            })
            .await
        else {
            panic!("expected formatting edits");
        };
        self.apply(changes)
    }

    async fn completion(&self) -> Arc<serde_json::Value> {
        let Answer::Completion(completion) = self
            .request(Query::Completion {
                byte: self.buffer.len_bytes() - 1,
                trigger: Trigger::Invoked,
            })
            .await
        else {
            panic!("expected completions");
        };
        completion
            .items
            .into_iter()
            .find(|item| item.payload.label == "StyleProbeType")
            .expect("expected the style probe auto-import")
            .payload
            .raw
    }

    async fn resolve_import(&self, raw: Arc<serde_json::Value>, expected: &str) {
        let answer = self
            .request(Query::Resolve {
                raw,
                identity: ItemIdentity { list: 0, index: 0 },
            })
            .await;
        let Answer::Resolved(resolved) = answer else {
            panic!("expected a resolved completion, got {answer:?}");
        };
        println!("resolved import: {:?}", resolved.additional);
        assert_eq!(
            resolved.additional,
            Additional::Valid(vec![(0..0, format!("{expected}\n\n"),)])
        );
    }

    async fn action(&self, needle: &str, kind: &str, matches: impl Fn(&Action) -> bool) -> Action {
        let start = self.buffer.to_string().find(needle).unwrap();
        let answer = self
            .request(Query::CodeActions {
                range: start..start + needle.len(),
                only: vec![kind.into()],
                trigger: ActionTrigger::Invoked,
            })
            .await;
        let Answer::CodeActions(actions) = answer else {
            panic!("expected code actions, got {answer:?}");
        };
        actions
            .iter()
            .find(|action| matches(action))
            .unwrap_or_else(|| {
                panic!(
                    "expected action among {:?}",
                    actions
                        .iter()
                        .map(|action| &action.title)
                        .collect::<Vec<_>>()
                );
            })
            .clone()
    }

    fn apply_workspace_edit(&self, edit: WorkspaceEdit) -> String {
        let [Operation::Edit { uri, edits, .. }] = edit.operations.as_slice() else {
            panic!("expected edits in one document, got {:?}", edit.operations);
        };
        assert_eq!(uri, &key_to_uri(&self.key).unwrap());
        self.apply(
            edits
                .iter()
                .map(|edit| {
                    // The fixtures are ASCII, so UTF-16 refactor offsets and LSP offsets agree.
                    let byte = |position| self.connection.encoding.byte(&self.buffer, position);
                    Change::new(
                        byte(edit.range.start)..byte(edit.range.end),
                        edit.new_text.clone(),
                    )
                })
                .collect(),
        )
    }

    fn apply(&self, changes: Vec<Change>) -> String {
        let mut buffer = self.buffer.snapshot();
        let mut selections = SelectionSet::caret(0);
        Transaction::new(changes, selections.clone(), selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap();
        buffer.to_string()
    }
}

#[test]
fn reformat_follows_semicolons_brace_and_bracket_spacing_and_indent() {
    with_server(
        "if(true){\n const value={a:[1,2]}\n}\n",
        None,
        async |client| {
            client.style(&STYLE_A);
            let before = client.format(&STYLE_A).await;
            client.style(&STYLE_B);
            let after = client.format(&STYLE_B).await;
            println!("formatted A: {before:?}; formatted B: {after:?}");
            assert_eq!(before, "if (true) {\n  const value = { a: [1, 2] };\n}\n");
            assert_eq!(after, "if (true) {\n    const value = {a: [ 1, 2 ]}\n}\n");
        },
    );
}

const PARTIAL_IMPORT: &str = "export type Result = StylePro\n";
const MISSING_IMPORT: &str = "export type Result = StyleProbeType\n";

#[test]
fn auto_import_follows_quote_type_only_and_path_style() {
    with_server(PARTIAL_IMPORT, Some(2304), async |client| {
        for (style, expected) in [(STYLE_A, IMPORT_A), (STYLE_B, IMPORT_B)] {
            // The list caches its module specifier. Change the other preferences
            // after listing to prove they reach resolve with that same path.
            let listing_style = Style {
                quote: if style.quote == Quote::Single {
                    Quote::Double
                } else {
                    Quote::Single
                },
                type_only_imports: !style.type_only_imports,
                ..style.clone()
            };
            client.style(&listing_style);
            let item = client.completion().await;
            client.style(&style);
            client.resolve_import(item, expected).await;
        }
    });
}

#[test]
fn completion_resolve_sees_a_style_pushed_while_the_list_was_open() {
    with_server(PARTIAL_IMPORT, Some(2304), async |client| {
        client.style(&STYLE_A);
        let old = client.completion().await;
        client.resolve_import(old, IMPORT_A).await;
        let pending = client.completion().await;
        client.style(&Style {
            import_path: STYLE_A.import_path,
            ..STYLE_B
        });
        client
            .resolve_import(
                pending,
                "import {StyleProbeType} from \"./lib/style-probe\"",
            )
            .await;
    });
}

#[test]
fn a_quick_fix_import_follows_the_style() {
    with_server(MISSING_IMPORT, Some(2304), async |client| {
        for (previous, current, expected) in
            [(STYLE_B, STYLE_A, IMPORT_A), (STYLE_A, STYLE_B, IMPORT_B)]
        {
            client.style(&previous);
            client.format(&previous).await;
            client.style(&current);
            let action = client
                .action("StyleProbeType", "quickfix", |action| {
                    action.title.starts_with("Add import from ")
                })
                .await;
            let answer = client
                .request(Query::ApplyAction {
                    action,
                    owner_id: 1,
                })
                .await;
            let Answer::Delivered(Delivered::EditThenCommand {
                edit,
                source: EditSource::Inline,
                ..
            }) = answer
            else {
                panic!("expected an inline import fix, got {answer:?}");
            };
            let text = client.apply_workspace_edit(edit);
            println!("quick-fix import: {text:?}");
            assert_eq!(text, format!("{expected}\n\n{MISSING_IMPORT}"));
        }
    });
}

#[test]
fn a_fix_all_resolved_after_a_style_change_follows_the_new_style() {
    let source = format!("{MISSING_IMPORT}export type Another = StyleProbeType\n");
    with_server(&source, Some(2304), async |client| {
        for (previous, current, expected) in
            [(STYLE_B, STYLE_A, IMPORT_A), (STYLE_A, STYLE_B, IMPORT_B)]
        {
            client.style(&previous);
            let action = client
                .action("StyleProbeType", "quickfix", |action| {
                    action.title == "Add all missing imports"
                })
                .await;
            assert!(action.edit.is_none());
            client.style(&current);
            let answer = client
                .request(Query::Deliver {
                    action,
                    purpose: Purpose::Apply,
                })
                .await;
            let Answer::Delivered(Delivered::EditThenCommand {
                edit,
                source: EditSource::Resolved,
                ..
            }) = answer
            else {
                panic!("expected a resolved fix-all edit, got {answer:?}");
            };
            let text = client.apply_workspace_edit(edit);
            println!("fix-all import: {text:?}");
            assert_eq!(text, format!("{expected}\n\n{source}"));
        }
    });
}

#[test]
fn a_refactor_applied_after_a_style_change_follows_the_new_style() {
    with_server(
        "export function compute(base: number) {\n  return base * 2 + 1\n}\n",
        None,
        async |client| {
            for (previous, current, expected) in [
                (STYLE_B, STYLE_A, "  const newLocal = base * 2 + 1;"),
                (STYLE_A, STYLE_B, "    const newLocal = base * 2 + 1"),
            ] {
                client.style(&previous);
                client.format(&previous).await;
                let action = client
                    .action("base * 2 + 1", "refactor.extract", |action| {
                        action.kind.as_deref() == Some("refactor.extract.constant")
                    })
                    .await;
                client.style(&current);
                let answer = client
                    .request(Query::ApplyAction {
                        action,
                        owner_id: 1,
                    })
                    .await;
                let Answer::Delivered(Delivered::Edit {
                    edit,
                    source: EditSource::TsserverRequest,
                    ..
                }) = answer
                else {
                    panic!("expected a tsserver refactor edit, got {answer:?}");
                };
                let text = client.apply_workspace_edit(edit);
                println!("extracted constant: {text:?}");
                assert_eq!(text.lines().nth(1), Some(expected));
                assert_eq!(text.lines().nth(2), Some("  return newLocal"));
            }
        },
    );
}

#[test]
fn a_format_change_applies_without_a_restart() {
    with_server("export const value = 1;\n", None, async |client| {
        client.style(&STYLE_A);
        assert_eq!(client.format(&STYLE_A).await, "export const value = 1;\n");
        client.style(&STYLE_B);
        // Keep the request's indentation fixed so only the pushed style changes.
        assert_eq!(client.format(&STYLE_A).await, "export const value = 1\n");
        assert_eq!(client.connection.generation, 1);
    });
}

#[test]
fn a_quick_fix_that_inserts_a_body_uses_the_resolved_indent() {
    with_server(
        "export function run() {\n  missing(1);\n}\n",
        Some(2304),
        async |client| {
            for (previous, current, indent) in
                [(STYLE_B, STYLE_A, "  "), (STYLE_A, STYLE_B, "    ")]
            {
                client.style(&previous);
                client.format(&previous).await;
                client.style(&current);
                // Prime this generation, then set a conflicting request indent.
                // The quick fix must read the active indent from the workspace payload.
                let probe = client
                    .request(Query::CodeActions {
                        range: 0..0,
                        only: vec!["quickfix".into()],
                        trigger: ActionTrigger::Invoked,
                    })
                    .await;
                assert!(matches!(probe, Answer::CodeActions(actions) if actions.is_empty()));
                client.format(&previous).await;
                let action = client
                    .action("missing", "quickfix", |action| {
                        action.title == "Add missing function declaration 'missing'"
                    })
                    .await;
                let answer = client
                    .request(Query::ApplyAction {
                        action,
                        owner_id: 1,
                    })
                    .await;
                let Answer::Delivered(Delivered::EditThenCommand {
                    edit,
                    source: EditSource::Inline,
                    ..
                }) = answer
                else {
                    panic!("expected a function declaration fix, got {answer:?}");
                };
                let text = client.apply_workspace_edit(edit);
                println!("missing function fixed: {text:?}");
                let body = text
                    .lines()
                    .find(|line| line.contains("throw new Error"))
                    .unwrap();
                assert_eq!(&body[..body.len() - body.trim_start().len()], indent);
            }
        },
    );
}
