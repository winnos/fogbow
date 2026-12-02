//! Generate refactor contracts against the pinned project-local TypeScript server.
#[path = "support/pinned_typescript.rs"]
mod pinned_typescript;
#[path = "support/process_groups.rs"]
mod process_groups;

use std::{
    collections::HashMap, fs, panic::AssertUnwindSafe, path::Path, sync::Arc, time::Duration,
};

use futures::FutureExt;
use tempest_lsp::lifecycle::{Connection, State};
use tempest_project::{DocumentKey, open_file};
use tempest_syntax::{SyntaxState, class_shape::class_at, language_for_path};
use tempest_ui::state::{
    documents::Documents,
    generate::{
        AccessorTarget, Checklist, Command as Generate, accessor_plan, generate_overrides,
        implement::{implementations, is_implementation_fix},
    },
    lsp::{Answer, Command, Environment, Event, Query, Session},
    override_members::{Base, Source, definition_query, inherited_methods, read_definitions},
    refactor::{Application, Direction, Sources, WorkspaceHistory},
};
use tokio::sync::oneshot;

struct Client<'a> {
    session: &'a Session,
    connection: Connection,
    key: &'a DocumentKey,
    version: u64,
    protocol: i32,
    root: &'a Path,
    diagnostics: Vec<tempest_lsp::diagnostics::Diagnostic>,
}

impl Client<'_> {
    async fn request(&self, query: Query) -> Result<Answer, String> {
        self.request_at(self.version, query).await
    }

    async fn request_at(&self, version: u64, query: Query) -> Result<Answer, String> {
        let (reply, incoming) = oneshot::channel();
        self.session.send(Command::Request {
            key: Some(self.key.clone()),
            version,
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
    with_typescript_project(source, &[], false, exercise);
}

fn with_typescript_project(
    source: &str,
    additional_files: &[(&str, &str)],
    no_implicit_override: bool,
    exercise: impl AsyncFnOnce(&Client<'_>, Documents),
) {
    with_typescript_named_project(
        "account.ts",
        source,
        additional_files,
        no_implicit_override,
        exercise,
    );
}

fn with_typescript_named_project(
    name: &str,
    source: &str,
    additional_files: &[(&str, &str)],
    no_implicit_override: bool,
    exercise: impl AsyncFnOnce(&Client<'_>, Documents),
) {
    let fixture = pinned_typescript::Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    fs::write(
        root.join("tsconfig.json"),
        serde_json::json!({
            "compilerOptions": {
                "types": [],
                "strict": true,
                "noImplicitOverride": no_implicit_override,
            },
            "typeAcquisition": { "enable": false },
        })
        .to_string(),
    )
    .unwrap();
    let path = root.join(name);
    fs::write(&path, source).unwrap();
    for (name, contents) in additional_files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    with_started_typescript(fixture, &root, &path, "typescript", exercise);
}

fn with_started_typescript(
    fixture: pinned_typescript::Fixture,
    root: &Path,
    path: &Path,
    language: &str,
    exercise: impl AsyncFnOnce(&Client<'_>, Documents),
) {
    let log = root.join("lsp.jsonl");
    let mut documents = Documents::default();
    let open = documents.request_open(path.to_owned(), None).unwrap();
    documents.complete_open(open.id, Ok(open_file(path).unwrap()));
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
                root.to_owned(),
                true,
                Environment {
                    log: Some(log.clone()),
                    ..Environment::default()
                },
                Some(tsdk),
            );
            session.send(Command::Open {
                key: key.clone(),
                language: language.into(),
                buffer,
                version,
            });
            let result = AssertUnwindSafe(tokio::time::timeout(Duration::from_secs(60), async {
                let mut ready = None;
                let mut protocol = None;
                let (connection, diagnostics) = loop {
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
                        Event::Synced {
                            key: synced,
                            local,
                            protocol: acknowledged,
                            ..
                        } if synced == key && local == version => {
                            protocol = Some(acknowledged);
                        }
                        Event::Diagnostics {
                            key: published,
                            batch,
                            ..
                        } if published == key => {
                            break (ready.expect("diagnostics before Ready"), batch.diagnostics);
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
                        protocol: protocol.expect("diagnostics before document synchronization"),
                        root,
                        diagnostics,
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
fn override_disables_a_default_shadowed_in_the_derived_module() {
    const CHILD: &str =
        "import { Base } from './base';\nconst fallback = 99;\nclass Child extends Base {}";
    const BASE: &str = "export const fallback = 1;\nexport class Base { f(value: number = fallback) { return value; } }";
    with_typescript_project(CHILD, &[("base.ts", BASE)], false, async |client, _| {
        let source = Arc::new(
            Source::parse(
                client.key.path().to_owned(),
                tempest_text::Buffer::new(CHILD),
            )
            .unwrap(),
        );
        let shape = source.declaration(CHILD.find("Child").unwrap()).unwrap();
        let methods = inherited_methods(
            Base { source, shape },
            true,
            false,
            async |source, heritage| {
                let Answer::Definitions(definitions) =
                    client.request(definition_query(source, heritage)).await?
                else {
                    panic!("Expected definitions");
                };
                Ok(read_definitions(definitions, &HashMap::new()))
            },
        )
        .await
        .unwrap();
        let [method] = methods.as_slice() else {
            panic!("Expected one method")
        };
        assert!(
            method
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("fallback"))
        );
    });
}

#[test]
fn override_imports_library_signature_types_from_the_existing_package_specifier() {
    const CHILD: &str = "import { LitElement } from 'lit';\nclass Child extends LitElement {}";
    let library = [
        (
            "node_modules/lit/package.json",
            r#"{"name":"lit","types":"index.d.ts"}"#,
        ),
        (
            "node_modules/lit/index.d.ts",
            "export { LitElement, PropertyValues } from '@lit/reactive-element';",
        ),
        (
            "node_modules/@lit/reactive-element/package.json",
            r#"{"name":"@lit/reactive-element","types":"development/reactive-element.d.ts"}"#,
        ),
        (
            "node_modules/@lit/reactive-element/development/reactive-element.d.ts",
            "export type PropertyValues = Map<string, unknown>;\nexport declare class LitElement { updated(changed: PropertyValues): void; }",
        ),
    ];
    with_typescript_project(CHILD, &library, false, async |client, documents| {
        let doc = documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let source = Arc::new(Source::parse(doc.path.clone(), buffer.snapshot()).unwrap());
        let shape = source.declaration(CHILD.find("Child").unwrap()).unwrap();
        let methods = inherited_methods(
            Base {
                source,
                shape: shape.clone(),
            },
            true,
            false,
            async |source, heritage| {
                let Answer::Definitions(definitions) =
                    client.request(definition_query(source, heritage)).await?
                else {
                    panic!("Expected definitions");
                };
                Ok(read_definitions(definitions, &HashMap::new()))
            },
        )
        .await
        .unwrap();
        let mut output = buffer.snapshot();
        let mut selections = doc.selections.clone();
        generate_overrides(
            buffer,
            &selections,
            &shape,
            tempest_ui::state::documents::Indentation {
                size: 4,
                tab_width: 4,
                insert_spaces: true,
            },
            &methods,
        )
        .unwrap()
        .apply(&mut output, &mut selections)
        .unwrap();
        let text = output.serialize();
        assert!(
            text.contains("import type { PropertyValues } from \"lit\";"),
            "{text}"
        );
    });
}

#[test]
fn override_members_follows_a_three_level_chain_with_an_unopened_middle_class() {
    const SOURCE: &str = r#"import { Middle } from "./middle";
type User = { name: string };
class Account extends Middle<User> {
    id = 1;
}
"#;
    const MIDDLE: &str = r#"import { AccountBase } from "./account-base";
export class Middle<T> extends AccountBase<T> {
    override status(): string { return "middle"; }
}
"#;
    const BASE: &str = include_str!("../../../fixtures/ts-sample/src/refactor-gen/account-base.ts");
    with_typescript_project(
        SOURCE,
        &[("middle.ts", MIDDLE), ("account-base.ts", BASE)],
        true,
        async |client, documents| {
            assert_eq!(documents.tabs.len(), 1);
            let doc = documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let source = Arc::new(Source::parse(doc.path.clone(), buffer.snapshot()).unwrap());
            let shape = source.declaration(SOURCE.find("Account").unwrap()).unwrap();
            let no_implicit_override =
                tempest_resolve::compiler_options(client.root, &doc.path, true)
                    .no_implicit_override
                    .unwrap_or_default();
            assert!(no_implicit_override);
            let mut visited_middle = false;
            let methods = inherited_methods(
                Base {
                    source,
                    shape: shape.clone(),
                },
                true,
                no_implicit_override,
                async |source, heritage| {
                    visited_middle |= source.path.ends_with("middle.ts");
                    let Answer::Definitions(definitions) =
                        client.request(definition_query(source, heritage)).await?
                    else {
                        panic!("expected definitions");
                    };
                    Ok(read_definitions(definitions, &HashMap::new()))
                },
            )
            .await
            .unwrap();
            assert!(visited_middle);
            assert_eq!(
                methods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
                ["status", "save"]
            );
            let mut output = buffer.snapshot();
            let mut selections = doc.selections.clone();
            let indentation = tempest_ui::state::documents::Indentation {
                size: 4,
                tab_width: 4,
                insert_spaces: true,
            };
            generate_overrides(buffer, &selections, &shape, indentation, &methods)
                .unwrap()
                .apply(&mut output, &mut selections)
                .unwrap();
            let text = output.serialize();
            assert!(
                text.contains("protected override save(value: User, ...others: User[]): string"),
                "{text}"
            );
            assert!(
                text.contains("return super.save(value, ...others);"),
                "{text}"
            );
            assert_eq!(text.matches("override status()").count(), 1, "{text}");
            assert!(text.contains("return super.status();"), "{text}");
        },
    );
}

#[test]
fn implement_requests_a_code_fix_without_published_diagnostics() {
    const SOURCE: &str =
        "// @ts-nocheck\ninterface Named { label(): string }\nclass Account implements Named {}\n";
    with_typescript(SOURCE, async |client, _| {
        assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        let start = SOURCE.find("Account").unwrap();
        let range = start..start + "Account".len();
        let Answer::CodeActions(actions) = client
            .request(Query::CodeFixes {
                range,
                codes: vec![2420],
            })
            .await
            .unwrap()
        else {
            panic!("expected TypeScript code actions");
        };
        assert!(actions.iter().any(is_implementation_fix), "{actions:?}");
    });
}

#[test]
fn implement_applies_only_checked_interface_and_abstract_members() {
    const SOURCE: &str = "// @ts-nocheck
interface Named { label(): string; code(): number; }
abstract class Base { protected abstract reset(): void; }
class Account extends Base implements Named {
    balance = 0;
}
";
    with_typescript(SOURCE, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
        let class = class_at(&syntax.snapshot(), buffer, SOURCE.find("Account").unwrap()).unwrap();
        let sources = Sources::capture(&documents, |key| {
            (key == client.key).then_some((client.version, client.protocol))
        });
        let target = || AccessorTarget {
            key: client.key,
            version: client.version,
            encoding: client.connection.encoding,
            sources: &sources,
            root: client.root,
        };
        let candidates =
            implementations(target(), &class, async |query| client.request(query).await)
                .await
                .unwrap();
        assert_eq!(candidates.names().len(), 3, "{:?}", candidates.names());
        let selected = candidates
            .names()
            .iter()
            .enumerate()
            .filter_map(|(index, name)| (name != "code").then_some(index));
        let plan = candidates.plan(target(), selected).unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let doc = documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let text = buffer.serialize();
        assert!(text.contains("protected reset(): void {"), "{text}");
        assert!(text.contains("label(): string {"), "{text}");
        assert!(!text.contains("code(): number {"), "{text}");
        assert_eq!(text.matches("Method not implemented.").count(), 2, "{text}");
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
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

#[cfg(target_os = "macos")]
#[test]
fn test_file_uses_the_coordinator_and_preserves_the_relative_import_ending() {
    use tempest_ui::state::generate::test_file::{self, TestFile};

    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let stem = format!("sample #{}", root.file_name().unwrap().to_str().unwrap());
    let source = root.join(format!("{stem}.ts"));
    fs::write(
        root.join("package.json"),
        r#"{"type":"module","devDependencies":{"vitest":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        &source,
        "import \"./helper.js\";\nexport const example = 42;\n",
    )
    .unwrap();
    let opened = open_file(&source).unwrap();
    let syntax = SyntaxState::new(language_for_path(&source).unwrap(), &opened.buffer).unwrap();
    let TestFile::Create { path, runner } = TestFile::find(Some(&root), &source).unwrap() else {
        panic!("expected a new test file");
    };
    assert_eq!(path, root.join(format!("{stem}.test.ts")));
    let mut documents = Documents::default();
    let plan = test_file::plan(
        &root,
        &path,
        runner,
        &source,
        Some(&syntax.snapshot()),
        &opened.buffer,
        &Sources::capture(&documents, |_| None),
    )
    .unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    assert!(
        matches!(plan.ops.as_slice(), [tempest_ui::state::refactor::FsOp::Create { path: created }] if created == &path)
    );
    assert!(!path.exists());
    let mut history = WorkspaceHistory::default();
    history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("import { test } from \"vitest\";"), "{text}");
    assert!(text.contains(&format!("import \"./{stem}.js\";")), "{text}");
    assert!(text.contains(&format!("test.todo(\"{stem}\");")), "{text}");
    assert!(
        history
            .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
            .unwrap()
            .is_empty()
    );
    assert!(!path.exists());
    assert!(source.exists());
}

#[test]
fn test_file_finds_an_existing_spec_through_a_symlinked_project_root() {
    use std::os::unix::fs::symlink;
    use tempest_ui::state::generate::test_file::TestFile;

    let project = tempfile::tempdir().unwrap();
    let real = project.path().join("real");
    let linked = project.path().join("link");
    fs::create_dir_all(real.join("src")).unwrap();
    symlink(&real, &linked).unwrap();
    let source = real.join("src/account.ts");
    fs::write(&source, "export const account = 0;").unwrap();
    assert!(matches!(
        TestFile::find(Some(&linked), &source),
        Err("No test runner detected")
    ));
    let test = real.join("src/account.spec.ts");
    fs::write(&test, "test.todo(\"account\");").unwrap();
    for path in [&source, &linked.join("src/account.ts")] {
        match TestFile::find(Some(&linked), path).unwrap() {
            TestFile::Open(path) => assert_eq!(path, test.canonicalize().unwrap()),
            TestFile::Create { .. } => panic!("would create a duplicate test"),
        }
    }
    assert!(!real.join("src/account.test.ts").exists());
}

#[test]
fn introduce_field_renames_the_declaration_and_all_references_with_one_undo() {
    use tempest_lsp::lifecycle::Encoding;
    use tempest_text::{SelectionSet, Transaction};
    use tempest_ui::state::{
        documents::Indentation,
        introduce_field::{Context, Occurrences, edits},
        refactor::{resolve, resolve_bytes},
    };

    let source =
        "export class Account {\n    existing = 0;\n    total() { return 6 * 7 + (6 * 7); }\n}\n";
    with_typescript(source, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap();
        let language = language_for_path(&doc.path).unwrap();
        let syntax = SyntaxState::new(language, before).unwrap();
        let start = source.find("6 * 7").unwrap();
        let context = Context::new(
            &syntax.snapshot(),
            before,
            start..start + 5,
            Indentation {
                size: 4,
                tab_width: 4,
                insert_spaces: true,
            },
            true,
        )
        .unwrap();
        let mut options = context.options();
        options.occurrences = Occurrences::All(2);
        assert!(edits(&context, options, "existing", None).is_none());
        let name = context.default_name();
        let edit = edits(&context, options, &name, None).unwrap();
        let mut after = before.snapshot();
        let mut selection = SelectionSet::caret(0);
        let record = Transaction::new(edit.changes.clone(), selection.clone(), selection.clone())
            .apply(&mut after, &mut selection)
            .unwrap();
        let plan = resolve_bytes(
            client.key,
            Some(client.version),
            edit.changes,
            &Sources::capture(&documents, |_| None),
            client.root,
        )
        .unwrap();
        assert!(plan.conflicts.is_empty());
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let version = documents.active().unwrap().version;
        client.session.send(Command::Change {
            key: client.key.clone(),
            records: vec![record],
            version,
        });
        let byte = Encoding::Utf16.byte(&after, edit.name);
        let Answer::WorkspaceEdit {
            edit: Some(rename),
            encoding,
        } = client
            .request_at(
                version,
                Query::Rename {
                    byte,
                    new_name: "stored".into(),
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected rename edits from TypeScript");
        };
        let plan = resolve(
            &rename,
            encoding,
            &Sources::capture(&documents, |key| {
                (key == client.key).then_some((version, client.protocol + 1))
            }),
            client.root,
        )
        .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        let [file] = plan.files.as_slice() else {
            panic!("expected one changed file")
        };
        assert_eq!(file.changes.len(), 3);
        for change in &file.changes {
            assert_eq!(after.slice(change.range.clone()).unwrap().to_string(), name);
            assert_eq!(change.text(), "stored");
        }
        assert!(
            history
                .continue_entry(Application::apply(plan, &mut documents, Duration::ZERO).unwrap())
        );
        let path = client.key.path();
        let renamed = fs::read_to_string(path).unwrap();
        assert!(renamed.contains("private stored = 6 * 7;"), "{renamed}");
        assert!(
            renamed.contains("return this.stored + (this.stored);"),
            "{renamed}"
        );
        assert!(
            history
                .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read_to_string(path).unwrap(), source);
        assert_eq!(
            documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            source
        );
    });
}

const PRICING: &str = include_str!("../../../fixtures/ts-sample/src/refactor-gen/pricing.ts");
const PRICING_CALLERS: &str =
    include_str!("../../../fixtures/ts-sample/src/refactor-gen/pricing-callers.ts");

#[test]
fn change_signature_reorders_unopened_calls_with_preview_conflicts_and_one_undo() {
    use tempest_syntax::call_sites::signature_at;
    use tempest_ui::state::{
        change_signature::{Form, Param, Rewrite, plan},
        refactor::{Preview, Row},
    };

    with_typescript_named_project(
        "pricing.ts",
        PRICING,
        &[("pricing-callers.ts", PRICING_CALLERS)],
        false,
        async |client, mut documents| {
            let path = client.key.path();
            let callers = client.root.join("pricing-callers.ts");
            let before = documents.active().unwrap().buffer.as_ref().unwrap();
            let syntax = SyntaxState::new(language_for_path(path).unwrap(), before).unwrap();
            let signature =
                signature_at(&syntax.snapshot(), before, PRICING.find("total").unwrap()).unwrap();
            let mut form = Form::from_signature(&signature, before, true);
            form.rows.swap(0, 1);
            form.rows.push(Param {
                name: "tax".into(),
                ty: "number".into(),
                call_value: "0".into(),
                ..Param::default()
            });
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::References {
                    byte: signature.symbol.start,
                })
                .await
                .unwrap()
            else {
                panic!("Expected a complete references answer");
            };
            assert!(targets.iter().any(|site| site.key.path() == callers));
            let plan = plan(
                Rewrite {
                    path,
                    version: Some(client.version),
                    before,
                    signature: &signature,
                    form: &form,
                },
                targets,
                Vec::new(),
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
            let preview = Preview::new(plan);
            assert_eq!(documents.tabs.len(), 1);
            assert_eq!(
                preview
                    .rows()
                    .iter()
                    .filter(|row| matches!(row, Row::File(_)))
                    .count(),
                2
            );
            assert_eq!(
                preview
                    .rows()
                    .iter()
                    .filter(|row| matches!(row, Row::Conflict(_)))
                    .count(),
                2
            );
            let plan = preview.plan();
            assert!(
                plan.conflicts
                    .iter()
                    .all(|conflict| !conflict.blocking && conflict.path == callers)
            );
            assert!(
                plan.conflicts
                    .iter()
                    .any(|conflict| conflict.reason.contains("spread"))
            );
            assert!(
                plan.conflicts
                    .iter()
                    .any(|conflict| conflict.reason.contains(".call"))
            );
            assert_eq!(fs::read_to_string(&callers).unwrap(), PRICING_CALLERS);
            let mut history = WorkspaceHistory::default();
            history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
            assert!(
                fs::read_to_string(path)
                    .unwrap()
                    .contains("total(quantity: number, price: number, tax: number)")
            );
            let updated = fs::read_to_string(&callers).unwrap();
            assert!(updated.contains("total(3, 12, 0)"));
            assert!(updated.contains("total(24, 5, 0)"));
            assert!(updated.contains("total(...tuple)"));
            assert!(updated.contains("total.call(null, 10, 2)"));
            assert!(
                history
                    .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(fs::read(path).unwrap(), PRICING.as_bytes());
            assert_eq!(fs::read(&callers).unwrap(), PRICING_CALLERS.as_bytes());
            assert_eq!(
                documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                PRICING
            );
        },
    );
}

#[test]
fn change_signature_blocks_a_retargeted_default_import_in_an_unopened_caller() {
    check_unopened_signature_alias(None);
}

#[test]
fn change_signature_rewrites_unopened_callers_through_renaming_reexports() {
    check_unopened_signature_alias(Some("work"));
    check_unopened_signature_alias(Some("default"));
}

fn check_unopened_signature_alias(reexported_name: Option<&str>) {
    use tempest_syntax::call_sites::signature_at;
    use tempest_ui::state::change_signature::{CallChecks, Form, Rewrite, plan_with_checked_calls};

    let barrel = reexported_name.is_some();
    let source = if reexported_name == Some("work") {
        "export function work(a: number, b: number) { return a - b; }"
    } else {
        "export default function work(a: number, b: number) { return a - b; }"
    };
    let caller_text = if barrel {
        "import { renamed as invoke } from './barrel';\nexport const result = invoke(1, 2);"
    } else {
        "import invoke from './account';\nexport const result = invoke(1, 2);"
    };
    let reexport = format!(
        "export {{ {} as renamed }} from './account';",
        reexported_name.unwrap_or("default")
    );
    with_typescript_project(
        source,
        &[
            ("caller.ts", caller_text),
            ("other.ts", source),
            ("barrel.ts", &reexport),
        ],
        false,
        async |client, documents| {
            let before = documents.active().unwrap().buffer.as_ref().unwrap();
            let path = client.key.path();
            let tree = SyntaxState::new(language_for_path(path).unwrap(), before)
                .unwrap()
                .snapshot();
            let signature = signature_at(&tree, before, source.find("work").unwrap()).unwrap();
            let mut form = Form::from_signature(&signature, before, true);
            form.rows.swap(0, 1);
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::References {
                    byte: signature.symbol.start,
                })
                .await
                .unwrap()
            else {
                panic!("Expected complete call references");
            };
            let caller = client.root.join("caller.ts");
            assert_eq!(documents.tabs.len(), 1);
            assert!(
                targets
                    .iter()
                    .any(|site| site.key.path() == caller && site.range.start.line == 1)
            );
            if !barrel {
                fs::write(&caller, caller_text.replace("./account", "./other")).unwrap();
            }
            let rewrite = Rewrite {
                path,
                version: Some(client.version),
                before,
                signature: &signature,
                form: &form,
            };
            let sources = Sources::capture(&documents, |_| None);
            let mut checks = CallChecks::prepare(&rewrite, &targets, &sources, client.root);
            let answer = client
                .request(checks.query().expect("unopened alias definition query"))
                .await
                .unwrap();
            checks.accept(answer);
            let plan = plan_with_checked_calls(
                rewrite,
                targets,
                Vec::new(),
                Vec::new(),
                &sources,
                client.root,
                Some(&checks),
            )
            .unwrap();
            assert_eq!(
                plan.conflicts
                    .iter()
                    .any(|conflict| conflict.blocking && conflict.path == caller),
                !barrel,
                "{:?}",
                plan.conflicts
            );
            let caller_edit = plan.files.iter().find(|file| file.key.path() == caller);
            if barrel {
                assert!(
                    caller_edit
                        .unwrap()
                        .changes
                        .iter()
                        .any(|change| change.text() == "2, 1")
                );
            } else {
                assert!(caller_edit.is_none());
            }
        },
    );
}

#[test]
fn change_signature_blocks_an_unopened_reference_to_a_replaced_callee() {
    use tempest_syntax::call_sites::signature_at;
    use tempest_ui::state::change_signature::{Form, Rewrite, plan};

    const SOURCE: &str = "export function work(a: number, b: number) { return a - b; }";
    const CALLER: &str = "import { work, work as alias } from './account';\nconst swap = (a: number, b: number) => a + b;\nexport const direct = work(1, 2);\nexport const aliased = alias(3, 4);\nimport * as ns from './account';\nexport const member = ns.work(5, 6);\n";
    with_typescript_project(
        SOURCE,
        &[("caller.ts", CALLER)],
        false,
        async |client, mut documents| {
            let before = documents.active().unwrap().buffer.as_ref().unwrap();
            let path = client.key.path();
            let syntax = SyntaxState::new(language_for_path(path).unwrap(), before).unwrap();
            let signature =
                signature_at(&syntax.snapshot(), before, SOURCE.find("work").unwrap()).unwrap();
            let mut form = Form::from_signature(&signature, before, true);
            form.rows.swap(0, 1);
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::References {
                    byte: signature.symbol.start,
                })
                .await
                .unwrap()
            else {
                panic!("Expected complete call references");
            };
            let caller = client.root.join("caller.ts");
            assert_eq!(documents.tabs.len(), 1);
            assert!(
                targets
                    .iter()
                    .any(|site| site.key.path() == caller && site.range.start.line == 2)
            );
            let replaced = CALLER.replace("work(1, 2)", "swap(1, 2)");
            fs::write(&caller, &replaced).unwrap();

            let plan = plan(
                Rewrite {
                    path,
                    version: Some(client.version),
                    before,
                    signature: &signature,
                    form: &form,
                },
                targets,
                Vec::new(),
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
            let [conflict] = plan.conflicts.as_slice() else {
                panic!("Expected a stale call conflict, got {:?}", plan.conflicts);
            };
            assert!(conflict.blocking);
            assert_eq!(conflict.path, caller);
            assert!(conflict.reason.starts_with("Line 3, column "));
            let caller_edit = plan
                .files
                .iter()
                .find(|file| file.key.path() == caller)
                .unwrap();
            assert_eq!(
                caller_edit
                    .changes
                    .iter()
                    .map(|change| change.text())
                    .collect::<Vec<_>>(),
                ["4, 3", "6, 5"]
            );
            assert!(Application::apply(plan, &mut documents, Duration::ZERO).is_err());
            assert_eq!(fs::read_to_string(&caller).unwrap(), replaced);
        },
    );
}

#[test]
fn change_signature_finds_all_references_from_an_unopened_declaration() {
    use tempest_ui::state::lsp::SignatureQuery;

    with_typescript_named_project(
        "pricing-callers.ts",
        PRICING_CALLERS,
        &[("pricing.ts", PRICING)],
        false,
        async |client, documents| {
            let byte = PRICING_CALLERS.find("total(12").unwrap();
            let Answer::Definitions(definitions) =
                client.request(Query::Definitions { byte }).await.unwrap()
            else {
                panic!("Expected a definition for the call");
            };
            let [definition] = definitions.as_slice() else {
                panic!("Expected one declaration");
            };
            assert_eq!(documents.tabs.len(), 1);
            assert_eq!(definition.target.key.path(), client.root.join("pricing.ts"));
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::SignatureSource {
                    target: definition.target.clone(),
                    operation: SignatureQuery::References,
                })
                .await
                .unwrap()
            else {
                panic!("Expected a complete reference answer from the unopened declaration");
            };
            assert!(
                targets
                    .iter()
                    .filter(|site| &site.key == client.key)
                    .count()
                    >= 4
            );
        },
    );
}

#[test]
fn change_signature_rename_merges_calls_imports_parameter_uses_and_jsdoc_without_overlap() {
    use tempest_syntax::call_sites::signature_at;
    use tempest_ui::state::change_signature::{Form, Rename, Rewrite, plan_with_renames};

    const SOURCE: &str = r#"/**
 * Calculate a line item.
 * @param price - Unit price.
 * @param quantity - Number of units.
 */
export function total(price: number, quantity: number): number {
    return quantity > 1 ? total(price, total(price, 1)) : price;
}
"#;
    with_typescript_named_project(
        "pricing.ts",
        SOURCE,
        &[("pricing-callers.ts", PRICING_CALLERS)],
        false,
        async |client, mut documents| {
            let path = client.key.path();
            let callers = client.root.join("pricing-callers.ts");
            let before = documents.active().unwrap().buffer.as_ref().unwrap();
            let syntax = SyntaxState::new(language_for_path(path).unwrap(), before).unwrap();
            let signature =
                signature_at(&syntax.snapshot(), before, SOURCE.find("total").unwrap()).unwrap();
            let mut form = Form::from_signature(&signature, before, true);
            form.rows.swap(0, 1);
            form.rows[1].name = "unitPrice".into();
            form.name = "quote".into();
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::References {
                    byte: signature.symbol.start,
                })
                .await
                .unwrap()
            else {
                panic!("Expected a complete references answer");
            };
            let mut renames = Vec::new();
            for (byte, new_name) in [
                (signature.name.start, &form.name),
                (
                    signature.parameters[0].name.as_ref().unwrap().range.start,
                    &form.rows[1].name,
                ),
            ] {
                let Answer::WorkspaceEdit {
                    edit: Some(edit),
                    encoding,
                } = client
                    .request(Query::Rename {
                        byte,
                        new_name: new_name.clone(),
                    })
                    .await
                    .unwrap()
                else {
                    panic!("Expected TypeScript rename edits");
                };
                renames.push(Rename { edit, encoding });
            }
            let plan = plan_with_renames(
                Rewrite {
                    path,
                    version: Some(client.version),
                    before,
                    signature: &signature,
                    form: &form,
                },
                targets,
                Vec::new(),
                renames,
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
            assert_eq!(plan.files.len(), 2);
            assert!(plan.conflicts.iter().all(|conflict| !conflict.blocking));
            for file in &plan.files {
                assert!(
                    file.changes
                        .windows(2)
                        .all(|edits| edits[0].range.end <= edits[1].range.start)
                );
            }
            let mut history = WorkspaceHistory::default();
            history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
            let source = fs::read_to_string(path).unwrap();
            assert!(
                source.contains("function quote(quantity: number, unitPrice: number)"),
                "{source}"
            );
            assert!(
                source.contains(
                    "return quantity > 1 ? quote(quote(1, unitPrice), unitPrice) : unitPrice;"
                ),
                "{source}"
            );
            assert!(
                source.contains(
                    "@param quantity - Number of units.\n * @param unitPrice - Unit price."
                ),
                "{source}"
            );
            let updated = fs::read_to_string(&callers).unwrap();
            assert!(updated.contains("import { quote }"), "{updated}");
            assert!(updated.contains("quote(3, 12)"), "{updated}");
            assert!(updated.contains("total(...tuple)"), "{updated}");
            assert!(updated.contains("total.call(null, 10, 2)"), "{updated}");
            assert!(
                history
                    .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(fs::read(path).unwrap(), SOURCE.as_bytes());
            assert_eq!(fs::read(&callers).unwrap(), PRICING_CALLERS.as_bytes());
        },
    );
}

#[test]
fn change_signature_rename_reaches_an_unopened_declaration() {
    use tempest_lsp::workspace_edit::Operation;
    use tempest_ui::state::lsp::SignatureQuery;

    with_typescript_named_project(
        "pricing-callers.ts",
        PRICING_CALLERS,
        &[("pricing.ts", PRICING)],
        false,
        async |client, documents| {
            let byte = PRICING_CALLERS.find("total(12").unwrap();
            let Answer::Definitions(definitions) =
                client.request(Query::Definitions { byte }).await.unwrap()
            else {
                panic!("Expected a definition for the call");
            };
            let [definition] = definitions.as_slice() else {
                panic!("Expected one definition");
            };
            let Answer::WorkspaceEdit {
                edit: Some(edit), ..
            } = client
                .request(Query::SignatureSource {
                    target: definition.target.clone(),
                    operation: SignatureQuery::Rename {
                        new_name: "quote".into(),
                    },
                })
                .await
                .unwrap()
            else {
                panic!("Expected a workspace rename for the unopened declaration");
            };
            assert_eq!(documents.tabs.len(), 1);
            assert!(edit.operations.iter().any(|operation| matches!(operation,
                Operation::Edit { uri, edits, .. } if uri.ends_with("/pricing.ts")
                    && edits.iter().any(|text| text.new_text == "quote")
            )));
        },
    );
}

#[test]
fn change_signature_from_an_unopened_declaration_rewrites_an_unopened_caller_with_one_undo() {
    use tempest_syntax::call_sites::signature_at;
    use tempest_ui::state::{
        change_signature::{Form, Rewrite, plan},
        lsp::SignatureQuery,
        refactor::{Preview, Row},
    };
    const BULK: &str =
        "import { total } from \"./pricing\";\n\nexport const bulk = total(2, 50);\n";

    with_typescript_named_project(
        "pricing-callers.ts",
        PRICING_CALLERS,
        &[("pricing.ts", PRICING), ("pricing-bulk.ts", BULK)],
        false,
        async |client, mut documents| {
            let declaration = client.root.join("pricing.ts");
            let bulk = client.root.join("pricing-bulk.ts");
            let byte = PRICING_CALLERS.find("total(12").unwrap();
            let Answer::Definitions(definitions) =
                client.request(Query::Definitions { byte }).await.unwrap()
            else {
                panic!("Expected a definition for the call");
            };
            let [definition] = definitions.as_slice() else {
                panic!("Expected one declaration");
            };
            assert_eq!(definition.target.key.path(), declaration);
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client
                .request(Query::SignatureSource {
                    target: definition.target.clone(),
                    operation: SignatureQuery::References,
                })
                .await
                .unwrap()
            else {
                panic!("Expected a complete reference answer from the unopened declaration");
            };
            assert!(targets.iter().any(|site| site.key.path() == bulk));
            let before = tempest_text::Buffer::new(PRICING);
            let syntax =
                SyntaxState::new(language_for_path(&declaration).unwrap(), &before).unwrap();
            let signature =
                signature_at(&syntax.snapshot(), &before, PRICING.find("total").unwrap()).unwrap();
            let mut form = Form::from_signature(&signature, &before, true);
            form.rows.swap(0, 1);
            let plan = plan(
                Rewrite {
                    path: &declaration,
                    version: None,
                    before: &before,
                    signature: &signature,
                    form: &form,
                },
                targets,
                Vec::new(),
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
            let preview = Preview::new(plan);
            assert_eq!(
                preview
                    .rows()
                    .iter()
                    .filter(|row| matches!(row, Row::File(_)))
                    .count(),
                3
            );
            let mut history = WorkspaceHistory::default();
            history.record(
                Application::apply(preview.plan(), &mut documents, Duration::ZERO).unwrap(),
            );
            assert_eq!(documents.tabs.len(), 1);
            assert!(
                fs::read_to_string(&declaration)
                    .unwrap()
                    .contains("total(quantity: number, price: number)")
            );
            assert!(fs::read_to_string(&bulk).unwrap().contains("total(50, 2)"));
            let open = || {
                documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize()
            };
            assert!(open().contains("total(3, 12)"));
            assert!(
                history
                    .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                    .unwrap()
                    .is_empty()
            );
            assert!(history.newest(Direction::Undo).is_none());
            assert_eq!(fs::read(&declaration).unwrap(), PRICING.as_bytes());
            assert_eq!(fs::read(&bulk).unwrap(), BULK.as_bytes());
            assert_eq!(
                documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                PRICING_CALLERS
            );
        },
    );
}

#[test]
fn safe_delete_symbol_removes_an_unused_exported_function_and_undo_restores_it() {
    use tempest_syntax::removal::removable_at;
    use tempest_ui::state::safe_delete::{UsageCheck, symbol_plan, symbol_usages};

    let source =
        "function obsolete() { return 1; }\nexport { obsolete };\nexport const keep = 1;\n";
    with_typescript(source, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), before).unwrap();
        let byte = source.find("obsolete").unwrap();
        let removal = removable_at(&syntax.snapshot(), before, byte).unwrap();
        let answer = client.request(Query::References { byte }).await;
        let mut usages = symbol_usages(
            answer,
            client.key,
            before,
            &removal,
            client.root,
            &HashMap::from([(client.key.clone(), before.snapshot())]),
        );
        assert!(removal.exported);
        let configured = client
            .request(Query::TypeScriptProjectConfigured)
            .await
            .unwrap();
        assert!(matches!(
            configured,
            Answer::TypeScriptProjectConfigured(true)
        ));
        usages.require_configured_project(true);
        assert_eq!(usages.check, UsageCheck::None);
        let sources = Sources::capture(&documents, |_| None);
        let plan = symbol_plan(
            client.key,
            Some(client.version),
            &removal,
            &sources,
            client.root,
        )
        .unwrap();
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        assert_eq!(
            fs::read_to_string(client.key.path()).unwrap(),
            "export const keep = 1;\n"
        );
        history
            .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
            .unwrap();
        assert_eq!(fs::read_to_string(client.key.path()).unwrap(), source);
    });
}

#[test]
fn safe_delete_symbol_reports_incomplete_references_for_an_inferred_js_project() {
    use tempest_syntax::removal::removable_at;
    use tempest_ui::state::safe_delete::{UsageCheck, symbol_usages};

    let source = "export function format() {}\n";
    let fixture = pinned_typescript::Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    let path = root.join("util.js");
    fs::write(&path, source).unwrap();
    fs::write(
        root.join("view.js"),
        "import { format } from './util.js'; format();",
    )
    .unwrap();
    with_started_typescript(
        fixture,
        &root,
        &path,
        "javascript",
        async |client, documents| {
            let doc = documents.active().unwrap();
            let before = doc.buffer.as_ref().unwrap();
            let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), before).unwrap();
            let byte = source.find("format").unwrap();
            let removal = removable_at(&syntax.snapshot(), before, byte).unwrap();
            let answer = client.request(Query::References { byte }).await;
            let mut usages = symbol_usages(
                answer,
                client.key,
                before,
                &removal,
                client.root,
                &HashMap::new(),
            );
            assert!(removal.exported);
            assert_eq!(usages.check, UsageCheck::None);
            let configured = client
                .request(Query::TypeScriptProjectConfigured)
                .await
                .unwrap();
            assert!(matches!(
                configured,
                Answer::TypeScriptProjectConfigured(false)
            ));
            usages.require_configured_project(false);
            assert_eq!(
                usages.check,
                UsageCheck::Unknown("TypeScript does not see the whole project".into())
            );
            assert_eq!(fs::read_to_string(client.key.path()).unwrap(), source);
        },
    );
}

#[test]
fn safe_delete_symbol_counts_the_import_and_call_in_an_unopened_script() {
    use tempest_syntax::removal::removable_at;
    use tempest_ui::state::safe_delete::{UsageCheck, symbol_usages};

    let source = "export function inUse() { return 1; }\n";
    let caller = (
        "use-account.ts",
        "import { inUse } from './account';\nexport const keep = inUse();\n",
    );
    with_typescript_project(source, &[caller], false, async |client, documents| {
        let doc = documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), before).unwrap();
        let byte = source.find("inUse").unwrap();
        let removal = removable_at(&syntax.snapshot(), before, byte).unwrap();
        let answer = client.request(Query::References { byte }).await;
        let fixture_links = tempfile::tempdir().unwrap();
        let alias = fixture_links.path().join("project");
        #[cfg(unix)]
        std::os::unix::fs::symlink(client.root, &alias).unwrap();
        let root = if cfg!(unix) { &alias } else { client.root };
        let usages = symbol_usages(
            answer,
            client.key,
            before,
            &removal,
            root,
            &HashMap::from([(client.key.clone(), before.snapshot())]),
        );
        assert_eq!(usages.check, UsageCheck::Found(2));
        assert_eq!(usages.files.len(), 1);
        assert_eq!(&*usages.files[0].label, caller.0);
    });
}

#[test]
fn safe_delete_symbol_keeps_module_scope_when_removing_the_last_export() {
    use tempest_syntax::removal::removable_at;
    use tempest_ui::state::safe_delete::symbol_plan;

    let script = ("script.ts", "const helper = 2;\n");
    let source = "const helper = 1;\nexport { unused };\nfunction unused() {}\n";
    with_typescript_project(source, &[script], false, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), before).unwrap();
        let byte = source.find("unused()").unwrap();
        let removal = removable_at(&syntax.snapshot(), before, byte).unwrap();
        let plan = symbol_plan(
            client.key,
            Some(client.version),
            &removal,
            &Sources::capture(&documents, |_| None),
            client.root,
        )
        .unwrap();
        Application::apply(plan, &mut documents, Duration::ZERO).unwrap();
        assert_eq!(
            fs::read_to_string(client.key.path()).unwrap(),
            "const helper = 1;\nexport {};\n"
        );
        assert_eq!(
            fs::read_to_string(client.root.join(script.0)).unwrap(),
            script.1
        );
    });
}

#[test]
fn safe_delete_parameter_removes_arguments_across_files_with_one_undo() {
    use tempest_syntax::removal::removable_at;
    use tempest_ui::state::safe_delete::{ParameterRemoval, UsageCheck, symbol_usages};

    let source = "export function combine(first: number, obsolete: number, last: number) { return first + last; }\nexport const local = combine(1, 2, 3);\n";
    let caller = (
        "caller.ts",
        "import { combine } from './account';\nexport const result = combine(4, 5, 6);\n",
    );
    with_typescript_project(source, &[caller], false, async |client, mut documents| {
        let doc = documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap();
        let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), before).unwrap();
        let byte = source.find("obsolete").unwrap();
        let removal = removable_at(&syntax.snapshot(), before, byte).unwrap();
        assert!(removal.parameter);
        let answer = client.request(Query::References { byte }).await;
        assert_eq!(
            symbol_usages(
                answer,
                client.key,
                before,
                &removal,
                client.root,
                &HashMap::from([(client.key.clone(), before.snapshot())])
            )
            .check,
            UsageCheck::None
        );
        let parameter = ParameterRemoval::find(client.key.path(), before, &removal).unwrap();
        let Answer::References {
            targets,
            capped: false,
            ..
        } = client
            .request(Query::References {
                byte: parameter.callable().symbol.start,
            })
            .await
            .unwrap()
        else {
            panic!("expected complete caller references")
        };
        let sources = Sources::capture(&documents, |_| None);
        let plan = parameter
            .plan(
                (client.key, client.version, before),
                targets,
                Vec::new(),
                &sources,
                client.root,
            )
            .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let changed = fs::read_to_string(client.key.path()).unwrap();
        assert!(
            changed.contains("combine(first: number, last: number)"),
            "{changed}"
        );
        assert!(changed.contains("combine(1, 3)"), "{changed}");
        let caller_path = client.root.join(caller.0);
        assert_eq!(
            fs::read_to_string(&caller_path).unwrap(),
            "import { combine } from './account';\nexport const result = combine(4, 6);\n"
        );
        history
            .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
            .unwrap();
        assert_eq!(fs::read_to_string(client.key.path()).unwrap(), source);
        assert_eq!(fs::read_to_string(caller_path).unwrap(), caller.1);
    });
}

const PROFILE_CARD: &str = include_str!("../../../fixtures/react-sample/src/profile-card.tsx");
const PROFILE_SECTION: &str =
    "<section onClick={showScore}><Badge label={initials} /><span>{props.score}</span></section>";

fn with_react_sample(exercise: impl AsyncFnOnce(&Client<'_>, Documents)) {
    with_react_sample_file("profile-card.tsx", None, exercise);
}

fn with_react_sample_file(
    filename: &str,
    replacement: Option<&str>,
    exercise: impl AsyncFnOnce(&Client<'_>, Documents),
) {
    with_react_sample_project(filename, replacement, &[], false, exercise);
}

fn with_react_sample_project(
    filename: &str,
    replacement: Option<&str>,
    additional_files: &[(&str, &str)],
    no_unused_locals: bool,
    exercise: impl AsyncFnOnce(&Client<'_>, Documents),
) {
    let fixture = pinned_typescript::Fixture::new(false);
    let root = fixture.0.path().canonicalize().unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/react-sample");
    for directory in ["types", "src"] {
        fs::create_dir(root.join(directory)).unwrap();
        for entry in fs::read_dir(sample.join(directory)).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), root.join(directory).join(entry.file_name())).unwrap();
        }
    }
    fs::copy(sample.join("tsconfig.json"), root.join("tsconfig.json")).unwrap();
    if no_unused_locals {
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("tsconfig.json")).unwrap()).unwrap();
        config["compilerOptions"]["noUnusedLocals"] = true.into();
        fs::write(root.join("tsconfig.json"), config.to_string()).unwrap();
    }
    for (name, contents) in additional_files {
        fs::write(root.join(name), contents).unwrap();
    }
    let path = root.join("src").join(filename);
    if let Some(replacement) = replacement {
        fs::write(&path, replacement).unwrap();
    }
    let language = if filename.ends_with(".jsx") {
        "javascriptreact"
    } else {
        "typescriptreact"
    };
    with_started_typescript(fixture, &root, &path, language, exercise);
}

async fn profile_extraction(
    client: &Client<'_>,
    documents: &Documents,
) -> (
    tempest_ui::state::react_refactor::Extraction,
    HashMap<usize, String>,
) {
    use tempest_ui::state::react_refactor::Extraction;
    let doc = documents.active().unwrap();
    let buffer = doc.buffer.as_ref().unwrap();
    let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
    let start = PROFILE_CARD.find(PROFILE_SECTION).unwrap();
    let extraction = Extraction::prepare(
        &doc.path,
        &syntax.snapshot(),
        buffer,
        start..start + PROFILE_SECTION.len(),
    )
    .unwrap();
    let mut types = HashMap::new();
    for prop in &extraction.props {
        let Answer::Hover(Some(hover)) = client
            .request(Query::Hover { byte: prop.hover })
            .await
            .unwrap()
        else {
            panic!("the pinned TypeScript server did not hover {}", prop.name);
        };
        let annotation = extraction
            .infer_type(prop, &hover)
            .unwrap_or_else(|| panic!("cannot parse {hover:?}"));
        types.insert(prop.hover, annotation);
    }
    (extraction, types)
}

#[test]
fn extract_component_warns_when_the_hover_type_cannot_move_with_the_prop() {
    use tempest_ui::state::react_refactor::{Extraction, Kind, Options};

    const SOURCE: &str = "import type * as Shapes from './shapes';\nexport type T = number;\n\
        export function View<T>(value: T) { return <span>{String(value)}{42 as Shapes.Score}</span>; }\n";
    const JSX: &str = "<span>{String(value)}{42 as Shapes.Score}</span>";
    with_react_sample_project(
        "profile-card.tsx",
        Some(SOURCE),
        &[("src/shapes.ts", "export type Score = number;\n")],
        false,
        async |client, documents| {
            let doc = documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
            let start = SOURCE.find(JSX).unwrap();
            let extraction = Extraction::prepare(
                &doc.path,
                &syntax.snapshot(),
                buffer,
                start..start + JSX.len(),
            )
            .unwrap();
            let prop = &extraction.props[0];
            let Answer::Hover(Some(hover)) = client
                .request(Query::Hover { byte: prop.hover })
                .await
                .unwrap()
            else {
                panic!("the pinned server did not hover the generic parameter");
            };
            let types = HashMap::from([(prop.hover, extraction.infer_type(prop, &hover).unwrap())]);
            for destination in [None, Some("src/GenericPart.tsx")] {
                let plan = extraction
                    .plan(
                        client.key.path(),
                        client.version,
                        Options {
                            name: "GenericPart",
                            kind: Kind::Functional,
                            destination,
                            types: &types,
                            trusted: true,
                        },
                        &Sources::capture(&documents, |_| None),
                        client.root,
                    )
                    .unwrap();
                assert!(
                    plan.conflicts.iter().any(|conflict| !conflict.blocking
                        && conflict.reason.contains("value")
                        && conflict.reason.contains("T")
                        && conflict.reason.contains("any")),
                    "{:?}",
                    plan.conflicts
                );
                let changes = plan
                    .files
                    .iter()
                    .flat_map(|file| &file.changes)
                    .map(|change| change.text())
                    .collect::<String>();
                assert!(changes.contains("value: any"), "{changes}");
                if destination.is_some() {
                    assert!(
                        changes.contains("import type * as Shapes from \"./shapes\";"),
                        "{changes}"
                    );
                }
            }
        },
    );
}

#[test]
fn extract_component_infers_real_tsx_props_and_undoes_in_one_step() {
    use tempest_ui::state::react_refactor::{Kind, Options};
    with_react_sample(async |client, mut documents| {
        assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        let (extraction, types) = profile_extraction(client, &documents).await;
        let plan = extraction
            .plan(
                client.key.path(),
                client.version,
                Options {
                    name: "ScorePanel",
                    kind: Kind::Functional,
                    destination: None,
                    types: &types,
                    trusted: true,
                },
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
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
        assert!(text.contains("function ScorePanel({ showScore, initials, score }: { showScore: () => void; initials: string; score: number; })"), "{text}");
        assert!(
            text.contains(
                "<ScorePanel showScore={showScore} initials={initials} score={props.score} />"
            ),
            "{text}"
        );
        assert!(text.contains("<section onClick={showScore}><Badge label={initials} /><span>{score}</span></section>"), "{text}");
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
            PROFILE_CARD
        );
    });
}

#[cfg(target_os = "macos")]
#[test]
fn extract_component_file_rewrites_imports_and_undo_trashes_the_created_file() {
    use tempest_ui::state::{
        react_refactor::{Extraction, Kind, Options},
        refactor::FsOp,
    };
    with_react_sample(async |client, mut documents| {
        assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        let (extraction, types) = profile_extraction(client, &documents).await;
        let alias_home = tempfile::tempdir().unwrap();
        let alias = alias_home.path().join("react");
        std::os::unix::fs::symlink(client.root, &alias).unwrap();
        let source_alias = alias.join("src/profile-card.tsx");
        assert_eq!(
            Extraction::default_path(&alias, &source_alias, "ScorePanel").unwrap(),
            "src/ScorePanel.tsx"
        );
        fs::create_dir(client.root.join("src/components")).unwrap();
        let name = format!(
            "ScorePanel{}",
            client
                .root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .trim_start_matches(".tmp")
        );
        let target = format!("src/components/{name}.tsx");
        let destination = client.root.join(&target);
        assert_eq!(
            Extraction::separate_path(&alias, &source_alias, &target).unwrap(),
            destination
        );
        let plan = extraction
            .plan(
                client.key.path(),
                client.version,
                Options {
                    name: &name,
                    kind: Kind::Functional,
                    destination: Some(&target),
                    types: &types,
                    trusted: true,
                },
                &Sources::capture(&documents, |_| None),
                &alias,
            )
            .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        assert!(matches!(plan.ops.as_slice(), [FsOp::Create { path }] if path == &destination));
        assert_eq!(plan.files.len(), 2);
        assert!(!destination.exists());
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let text = fs::read_to_string(&destination).unwrap();
        assert!(
            text.contains("import { Badge } from \"../badge.js\";"),
            "{text}"
        );
        assert!(text.contains(&format!("export function {name}")), "{text}");
        assert!(text.contains("score: number"), "{text}");
        let changed = documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        assert!(
            changed.contains(&format!(
                "import {{ {name} }} from \"./components/{name}.js\";"
            )),
            "{changed}"
        );
        assert!(
            changed.contains(&format!(
                "<{name} showScore={{showScore}} initials={{initials}} score={{props.score}} />"
            )),
            "{changed}"
        );
        assert!(
            history
                .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                .unwrap()
                .is_empty()
        );
        assert!(!destination.exists());
        assert!(history.newest(Direction::Undo).is_none());
        assert_eq!(
            documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            PROFILE_CARD
        );
        assert_eq!(fs::read_to_string(&source_alias).unwrap(), PROFILE_CARD);
    });
}

#[test]
fn extract_component_file_leaves_no_unused_source_import_under_no_unused_locals() {
    use tempest_ui::state::react_refactor::{Kind, Options};
    let extracted = std::cell::RefCell::new((String::new(), String::new()));
    with_react_sample(async |client, mut documents| {
        let (extraction, types) = profile_extraction(client, &documents).await;
        let plan = extraction
            .plan(
                client.key.path(),
                client.version,
                Options {
                    name: "ScorePanel",
                    kind: Kind::Functional,
                    destination: Some("src/ScorePanel.tsx"),
                    types: &types,
                    trusted: true,
                },
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
        Application::apply(plan, &mut documents, Duration::ZERO).unwrap();
        let source = documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        assert!(
            source.contains("score={props.score}"),
            "member props are passed by value: {source}"
        );
        let component = fs::read_to_string(client.root.join("src/ScorePanel.tsx")).unwrap();
        extracted.replace((source, component));
    });
    let (source, component) = extracted.into_inner();
    let published = std::cell::RefCell::new(Vec::new());
    for no_unused_locals in [false, true] {
        with_react_sample_project(
            "profile-card.tsx",
            Some(source.as_str()),
            &[("src/ScorePanel.tsx", component.as_str())],
            no_unused_locals,
            async |client, _| {
                published.borrow_mut().push((
                    no_unused_locals,
                    client
                        .diagnostics
                        .iter()
                        .map(|diagnostic| (diagnostic.severity, diagnostic.message.clone()))
                        .collect::<Vec<_>>(),
                ));
            },
        );
    }
    let published = published.into_inner();
    assert!(
        published
            .iter()
            .all(|(_, diagnostics)| diagnostics.is_empty()),
        "{published:?}\n{source}"
    );
}

#[test]
fn extract_component_file_keeps_imports_with_references_left_in_the_source() {
    use tempest_ui::state::react_refactor::{Extraction, Kind, Options};

    const SOURCE: &str = "import Part, { Left, Right, type Props, type Score } from './parts';\n\
        export function View(props: Props) {\n\
          const Score = 1;\n\
          const extra: Score = Score;\n\
          return <main><Left score={1 as Score} /><Part /><Right value={props.value + extra} /></main>;\n\
        }\n";
    const MOVED: &str = "<Left score={1 as Score} /><Part />";
    const PARTS: &str = "export type Props = { value: number };\n\
        export type Score = number;\n\
        export default function Part() { return <i />; }\n\
        export function Left({ score }: { score: Score }) { return <i>{score}</i>; }\n\
        export function Right(props: Props) { return <i>{props.value}</i>; }\n";
    with_react_sample_project(
        "profile-card.tsx",
        Some(SOURCE),
        &[("src/parts.tsx", PARTS)],
        true,
        async |client, mut documents| {
            assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
            let doc = documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let syntax = SyntaxState::new(language_for_path(&doc.path).unwrap(), buffer).unwrap();
            let start = SOURCE.find(MOVED).unwrap();
            let extraction = Extraction::prepare(
                &doc.path,
                &syntax.snapshot(),
                buffer,
                start..start + MOVED.len(),
            )
            .unwrap();
            let plan = extraction
                .plan(
                    client.key.path(),
                    client.version,
                    Options {
                        name: "Extracted",
                        kind: Kind::Functional,
                        destination: Some("src/Extracted.tsx"),
                        types: &HashMap::new(),
                        trusted: true,
                    },
                    &Sources::capture(&documents, |_| None),
                    client.root,
                )
                .unwrap();
            Application::apply(plan, &mut documents, Duration::ZERO).unwrap();
            let buffer = documents.active().unwrap().buffer.as_ref().unwrap();
            let syntax =
                SyntaxState::new(language_for_path(client.key.path()).unwrap(), buffer).unwrap();
            assert!(
                !syntax.tree().root_node().has_error(),
                "{}",
                buffer.serialize()
            );
            let mut imports = tempest_syntax::top_level::scan(&syntax.snapshot(), buffer)
                .imports
                .into_iter()
                .map(|binding| binding.name)
                .collect::<Vec<_>>();
            imports.sort();
            assert_eq!(imports, ["Extracted", "Props", "Right", "Score"]);
            let created = fs::read_to_string(client.root.join("src/Extracted.tsx")).unwrap();
            assert!(
                created.contains("import Part from \"./parts\";"),
                "{created}"
            );
            assert!(
                created.contains("import { Left } from \"./parts\";"),
                "{created}"
            );
            assert!(
                created.contains("import { type Score } from \"./parts\";"),
                "{created}"
            );
        },
    );
}

#[test]
fn convert_to_function_counter_applies_and_undoes_with_clean_pinned_diagnostics() {
    use tempest_ui::state::react_refactor::Conversion;
    let before = include_str!("../../../fixtures/react-sample/src/counter.tsx");
    let converted = std::cell::RefCell::new(String::new());
    with_react_sample_file("counter.tsx", None, async |client, mut documents| {
        assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        let plan = Conversion::ToFunction
            .plan(
                client.key.path(),
                client.version,
                before.find("Counter").unwrap(),
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        assert_eq!(plan.files.len(), 1);
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        let source = |documents: &Documents| {
            documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
        };
        let after = source(&documents);
        assert!(after.contains("export function Counter"), "{after}");
        assert!(after.contains("setCount(count + 1)"), "{after}");
        assert!(
            after.contains("<button onClick={increment}>{componentProps.label}: {count}</button>"),
            "{after}"
        );
        converted.replace(after);
        assert!(
            history
                .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
                .unwrap()
                .is_empty()
        );
        assert_eq!(source(&documents), before);
        assert!(history.newest(Direction::Undo).is_none());
    });
    with_react_sample_file(
        "counter.tsx",
        Some(&converted.into_inner()),
        async |client, _| {
            assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        },
    );
}

#[test]
fn convert_to_function_refuses_legacy_timer_with_lifecycle_reason() {
    use tempest_ui::state::react_refactor::Conversion;
    with_react_sample_file("legacy-timer.tsx", None, async |client, documents| {
        let error = Conversion::ToFunction
            .plan(
                client.key.path(),
                client.version,
                include_str!("../../../fixtures/react-sample/src/legacy-timer.tsx")
                    .find("LegacyTimer")
                    .unwrap(),
                &Sources::capture(&documents, |_| None),
                client.root,
            )
            .unwrap_err();
        assert!(
            error.contains("lifecycle method componentDidUpdate"),
            "{error}"
        );
    });
}

#[test]
fn convert_to_class_refuses_a_direct_call_to_an_anonymous_default_export() {
    use tempest_ui::state::react_refactor::Conversion;

    const SOURCE: &str = "export default function () { return <span />; }\n";
    with_react_sample_project(
        "profile-card.tsx",
        Some(SOURCE),
        &[(
            "src/caller.ts",
            "import View from './profile-card';\nView();\n",
        )],
        false,
        async |client, documents| {
            let sources = Sources::capture(&documents, |_| None);
            let conversion = Conversion::ToClass
                .prepare(
                    client.key.path(),
                    client.version,
                    SOURCE.find("function").unwrap(),
                    &sources,
                    client.root,
                )
                .unwrap();
            let byte = conversion.reference_bytes().next().unwrap();
            let Answer::References {
                targets,
                capped: false,
                ..
            } = client.request(Query::References { byte }).await.unwrap()
            else {
                panic!("Expected the default export's references");
            };
            let reason = conversion.finish(Some((targets, &sources))).unwrap_err();
            assert!(
                reason.contains("called directly at src/caller.ts:2"),
                "{reason}"
            );
        },
    );
}

#[test]
fn convert_to_class_badge_keeps_jsdoc_props_on_the_pinned_server() {
    use tempest_ui::state::react_refactor::Conversion;
    let before = include_str!("../../../fixtures/react-sample/src/badge.jsx");
    let converted = std::cell::RefCell::new(String::new());
    with_react_sample_file("badge.jsx", None, async |client, mut documents| {
        assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        let sources = Sources::capture(&documents, |_| None);
        let conversion = Conversion::ToClass
            .prepare(
                client.key.path(),
                client.version,
                before.find("Badge").unwrap(),
                &sources,
                client.root,
            )
            .unwrap();
        let byte = conversion.reference_bytes().next().unwrap();
        let Answer::References {
            targets,
            capped: false,
            ..
        } = client.request(Query::References { byte }).await.unwrap()
        else {
            panic!("Expected complete Badge references");
        };
        let plan = conversion.finish(Some((targets, &sources))).unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        Application::apply(plan, &mut documents, Duration::ZERO).unwrap();
        let after = documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        assert!(
            after.contains("@extends {Component<{ label: string }>"),
            "{after}"
        );
        assert!(after.contains("const { label } = this.props;"), "{after}");
        converted.replace(after);
    });
    with_react_sample_file(
        "badge.jsx",
        Some(&converted.into_inner()),
        async |client, _| {
            assert!(client.diagnostics.is_empty(), "{:?}", client.diagnostics);
        },
    );
}
