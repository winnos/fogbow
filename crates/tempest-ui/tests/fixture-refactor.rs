//! Wire contracts exercised against the pinned project-local TypeScript server.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tempest_lsp::{
    capabilities,
    code_action::{self, Action, Delivered, EditSource, Purpose, Trigger},
    command::{self, RefactorArgs},
    definition::{self, Location},
    diagnostics::Diagnostic,
    discovery,
    file_ops::{self, FileRename},
    lifecycle::{Connection, Encoding, Event, Options, Server, State},
    rename::{self, Prepared},
    rpc::{Direction, Error, ResponseError, Router, TraceRecord},
    sync::{Position, Range, path_to_uri},
    workspace_edit::{Operation, TextEdit, WorkspaceEdit},
};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};
use tokio::{process::Command, sync::mpsc, time};

const OPERATIONS: &str = "src/refactor/library/operations.ts";
const CONSUMER: &str = "src/refactor/consumer.ts";
const CRLF: &str = "crlf.ts";
const APPLY: &str = "workspace/applyEdit";
const RENAME: &str = "_typescript.rename";
const CANCELLED: &str = "cancelled";
const SETTLE: Duration = Duration::from_millis(250);
static SERVER: Mutex<()> = Mutex::new(());

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}

fn launcher() -> PathBuf {
    let bin = sample().join("node_modules/.bin/typescript-language-server");
    assert!(bin.is_file(), "Run fixtures/ts-sample/prepare.sh first");
    bin
}

fn run(future: impl Future<Output = ()>) {
    let _server = SERVER.lock().unwrap_or_else(|error| error.into_inner());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            time::timeout(Duration::from_secs(90), future)
                .await
                .expect("pinned refactor server timed out");
        });
}

fn copy_fixture() -> tempfile::TempDir {
    fn copy(source: &Path, target: &Path) {
        for entry in fs::read_dir(source).unwrap().map(Result::unwrap) {
            if matches!(
                entry.file_name().to_str(),
                Some("node_modules" | "perf" | "stress")
            ) {
                continue;
            }
            let destination = target.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                fs::create_dir(&destination).unwrap();
                copy(&entry.path(), &destination);
            } else {
                fs::copy(entry.path(), destination).unwrap();
            }
        }
    }

    let temporary = tempfile::tempdir().unwrap();
    let source = sample();
    copy(&source, temporary.path());
    std::os::unix::fs::symlink(
        source.join("node_modules"),
        temporary.path().join("node_modules"),
    )
    .unwrap();
    temporary
}

fn file_snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn collect(dir: &Path, snapshot: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                collect(&entry.path(), snapshot);
            } else if kind.is_file() {
                snapshot.insert(
                    entry.path(),
                    (
                        fs::read(entry.path()).unwrap(),
                        entry.metadata().unwrap().modified().unwrap(),
                    ),
                );
            }
        }
    }
    let mut snapshot = BTreeMap::new();
    collect(root, &mut snapshot);
    snapshot
}

#[derive(Clone)]
struct Source {
    path: PathBuf,
    uri: String,
    text: String,
}

impl Source {
    fn read(root: &Path, file: &str) -> Self {
        let path = root.join(file).canonicalize().unwrap();
        Self {
            uri: path_to_uri(&path).unwrap(),
            text: fs::read_to_string(&path).unwrap(),
            path,
        }
    }

    fn range(&self, needle: &str, selection: bool) -> Range {
        let start = self
            .text
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"));
        let buffer = Buffer::new(&self.text);
        // Buffer normalizes line endings. Measure the offset in its text.
        let start = self.text[..start].replace("\r\n", "\n").len();
        let end = start + if selection { needle.len() } else { 0 };
        Range {
            start: Encoding::Utf16.position(&buffer, start),
            end: Encoding::Utf16.position(&buffer, end),
        }
    }

    async fn open(&self, router: &Router) {
        router
            .notify(
                "textDocument/didOpen",
                json!({"textDocument":{
                    "uri":self.uri,"languageId":"typescript","version":1,"text":self.text
                }}),
            )
            .await
            .unwrap();
    }

    async fn change(&self, router: &Router, edit: &WorkspaceEdit) {
        let mut buffer = Buffer::new(&self.text);
        let mut selection = SelectionSet::caret(0);
        let transaction = Transaction::new(
            changes(&buffer, document_edits(edit, &self.uri)),
            selection.clone(),
            selection.clone(),
        )
        .apply(&mut buffer, &mut selection)
        .unwrap();
        let (_, content) =
            tempest_lsp::sync::content_changes(&transaction, Encoding::Utf16).unwrap();
        router
            .notify(
                "textDocument/didChange",
                json!({
                    "textDocument":{"uri":self.uri,"version":2},"contentChanges":content
                }),
            )
            .await
            .unwrap();
    }
}

struct Probe {
    server: Server,
    events: mpsc::UnboundedReceiver<Event>,
    wire: Arc<Mutex<Vec<(Direction, Value)>>>,
}

impl Probe {
    async fn start(root: &Path) -> Self {
        let _bin = launcher();
        let root = root.canonicalize().unwrap();
        let mut options = Options::new(root.clone(), path_to_uri(&root).unwrap());
        let wire = Arc::new(Mutex::new(Vec::new()));
        let log = wire.clone();
        options.trace = Some(Arc::new(move |record| {
            if let TraceRecord::Message { direction, message } = record {
                log.lock().unwrap().push((direction, message));
            }
        }));
        let (server, events) = Server::start(
            discovery::discover(&root, true, &options.path, None),
            options,
        );
        let mut probe = Self {
            server,
            events,
            wire,
        };
        probe.ready(1).await;
        probe
    }

    async fn ready(&mut self, expected: u64) {
        loop {
            match self
                .events
                .recv()
                .await
                .expect("server exited before ready")
            {
                Event::State {
                    state:
                        State::Ready {
                            generation,
                            encoding,
                        },
                    ..
                } => {
                    assert_eq!(generation, expected);
                    assert_eq!(encoding, Encoding::Utf16);
                    return;
                }
                Event::State {
                    state: State::Stopped(reason) | State::NotFound(reason),
                    ..
                } => {
                    panic!("{reason}");
                }
                _ => (),
            }
        }
    }

    fn connection(&self) -> Connection {
        self.server.connection().unwrap()
    }

    async fn open(&mut self, source: &Source) -> Vec<Diagnostic> {
        source.open(&self.connection().router).await;
        loop {
            match self
                .events
                .recv()
                .await
                .expect("server exited before diagnostics")
            {
                Event::Diagnostics(batch) if batch.uri == source.uri => {
                    assert!(batch.diagnostics.is_empty(), "{:?}", batch.diagnostics);
                    return batch.diagnostics;
                }
                Event::State {
                    state: State::Stopped(reason),
                    ..
                } => panic!("{reason}"),
                _ => (),
            }
        }
    }

    async fn baseline(&mut self, root: &Path) {
        for file in [OPERATIONS, CONSUMER] {
            self.open(&Source::read(root, file)).await;
        }
    }

    async fn stop(mut self) {
        self.server.shutdown().await;
    }
}

struct Case {
    file: &'static str,
    needle: &'static str,
    selection: bool,
    kind: &'static str,
    refactor: &'static str,
    action: &'static str,
}

const EXPRESSION: &str = "base * 2 + 1";
const TYPE: &str = "{ name: string; points: number }";
const ARROW: &str = "(value: number) => value + 1";
const CONSTANT: Case = Case {
    file: OPERATIONS,
    needle: EXPRESSION,
    selection: true,
    kind: "refactor.extract.constant",
    refactor: "Extract Symbol",
    action: "constant_scope_0",
};
const FUNCTION: Case = Case {
    file: OPERATIONS,
    needle: EXPRESSION,
    selection: true,
    kind: "refactor.extract.function",
    refactor: "Extract Symbol",
    action: "function_scope_0",
};
const ALIAS: Case = Case {
    file: OPERATIONS,
    needle: TYPE,
    selection: true,
    kind: "refactor.extract.type",
    refactor: "Extract type",
    action: "Extract to type alias",
};
const CASES: &[Case] = &[
    CONSTANT,
    FUNCTION,
    Case {
        action: "function_scope_1",
        ..FUNCTION
    },
    ALIAS,
    Case {
        kind: "refactor.extract.interface",
        action: "Extract to interface",
        ..ALIAS
    },
    Case {
        file: OPERATIONS,
        needle: "doubled",
        selection: false,
        kind: "refactor.inline.variable",
        refactor: "Inline variable",
        action: "Inline variable",
    },
    Case {
        file: OPERATIONS,
        needle: "label: string, count: number",
        selection: true,
        kind: "refactor.rewrite.parameters.toDestructured",
        refactor: "Convert parameters to destructured object",
        action: "Convert parameters to destructured object",
    },
    Case {
        file: OPERATIONS,
        needle: "defaultExample",
        selection: false,
        kind: "refactor.rewrite.export.named",
        refactor: "Convert export",
        action: "Convert default export to named export",
    },
    Case {
        file: CONSUMER,
        needle: "namedExample",
        selection: false,
        kind: "refactor.rewrite.export.default",
        refactor: "Convert export",
        action: "Convert named export to default export",
    },
    Case {
        file: OPERATIONS,
        needle: ARROW,
        selection: true,
        kind: "refactor.rewrite.arrow.braces.add",
        refactor: "Add or remove braces in an arrow function",
        action: "Add braces to arrow function",
    },
    Case {
        file: OPERATIONS,
        needle: "{ return value + 2; }",
        selection: true,
        kind: "refactor.rewrite.arrow.braces.remove",
        refactor: "Add or remove braces in an arrow function",
        action: "Remove braces from arrow function",
    },
    Case {
        file: OPERATIONS,
        needle: ARROW,
        selection: true,
        kind: "refactor.rewrite.function.named",
        refactor: "Convert arrow function or function expression",
        action: "Convert to named function",
    },
    Case {
        file: OPERATIONS,
        needle: ARROW,
        selection: true,
        kind: "refactor.rewrite.function.anonymous",
        refactor: "Convert arrow function or function expression",
        action: "Convert to anonymous function",
    },
    Case {
        file: OPERATIONS,
        needle: "function (value: number)",
        selection: false,
        kind: "refactor.rewrite.function.arrow",
        refactor: "Convert arrow function or function expression",
        action: "Convert to arrow function",
    },
    Case {
        file: OPERATIONS,
        needle: TYPE,
        selection: true,
        kind: "refactor.rewrite.function.returnType",
        refactor: "Infer function return type",
        action: "Infer function return type",
    },
];

async fn actions(connection: Connection, source: &Source, case: &Case) -> Vec<Action> {
    code_action::request(
        connection,
        &source.uri,
        source.range(case.needle, case.selection),
        &[],
        &["refactor"],
        Trigger::Invoked,
    )
    .await
    .unwrap()
}

fn arguments(action: &Action) -> &Value {
    let command = action
        .command
        .as_ref()
        .unwrap_or_else(|| panic!("missing command in {}", action.raw));
    assert_eq!(command.command, "_typescript.applyRefactoring");
    let [args] = command.arguments.as_deref().unwrap() else {
        panic!("expected one refactoring argument: {command:?}");
    };
    args
}

async fn action(connection: Connection, source: &Source, case: &Case) -> Action {
    actions(connection, source, case)
        .await
        .into_iter()
        .find(|row| {
            row.kind.as_deref() == Some(case.kind)
                && row
                    .raw
                    .pointer("/command/arguments/0/action")
                    .and_then(Value::as_str)
                    == Some(case.action)
        })
        .unwrap_or_else(|| panic!("{} was not offered for {:?}", case.action, case.needle))
}

async fn preview(connection: Connection, action: &Action) -> Value {
    let args = RefactorArgs::parse(arguments(action)).unwrap();
    let raw = command::get_edits_for_refactor(connection, &args)
        .await
        .unwrap();
    assert_eq!(raw["type"], "response");
    assert_eq!(raw["command"], "getEditsForRefactor");
    assert_eq!(raw["success"], true, "{raw}");
    assert!(raw.get("edits").is_none(), "{raw}");
    assert!(
        raw["body"]["edits"]
            .as_array()
            .is_some_and(|edits| !edits.is_empty()),
        "{raw}"
    );
    raw["body"].clone()
}

fn position(value: &Value) -> Position {
    Position {
        line: usize::try_from(value["line"].as_u64().unwrap().checked_sub(1).unwrap()).unwrap(),
        character: usize::try_from(value["offset"].as_u64().unwrap().checked_sub(1).unwrap())
            .unwrap(),
    }
}

fn expected_text_edits(file: &Value) -> Vec<TextEdit> {
    file["textChanges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| TextEdit {
            range: Range {
                start: position(&change["start"]),
                end: position(&change["end"]),
            },
            new_text: change["newText"].as_str().unwrap().into(),
            annotation: None,
        })
        .collect()
}

fn document_edits<'a>(edit: &'a WorkspaceEdit, document: &str) -> &'a [TextEdit] {
    edit.operations
        .iter()
        .find_map(|operation| match operation {
            Operation::Edit {
                uri,
                version: None,
                edits,
            } if uri == document => Some(edits.as_slice()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected unversioned edits to {document}: {edit:?}"))
}

fn changes(buffer: &Buffer, edits: &[TextEdit]) -> Vec<Change> {
    edits
        .iter()
        .map(|item| {
            let start = Encoding::Utf16.byte(buffer, item.range.start);
            let end = Encoding::Utf16.byte(buffer, item.range.end);
            Change::new(start..end, &item.new_text)
        })
        .collect()
}

fn check_placeholder(source: &Source, body: &Value, placeholder: &str) {
    let [file] = body["edits"].as_array().unwrap().as_slice() else {
        panic!("expected one file: {body}");
    };
    assert_eq!(file["fileName"], json!(source.path));
    assert_eq!(body["renameFilename"], json!(source.path));
    let rename = position(&body["renameLocation"]);
    let mut buffer = Buffer::new(&source.text);
    let identifier = |buffer: &Buffer| {
        let text = buffer.to_string();
        let byte = Encoding::Utf16.byte(buffer, rename);
        text[byte..]
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .unwrap()
            .to_owned()
    };
    assert_ne!(identifier(&buffer), placeholder);
    let mut selection = SelectionSet::caret(0);
    Transaction::new(
        changes(&buffer, &expected_text_edits(file)),
        selection.clone(),
        selection.clone(),
    )
    .apply(&mut buffer, &mut selection)
    .unwrap();
    assert_eq!(identifier(&buffer), placeholder);
    if source.text.contains("\r\n") {
        assert!(buffer.serialize().ends_with("\r\n"));
        assert!(!buffer.serialize().replace("\r\n", "").contains('\n'));
    }
}

async fn pushed_edit(probe: &mut Probe) -> (WorkspaceEdit, tempest_lsp::rpc::Responder) {
    loop {
        if let Event::ApplyEdit {
            server,
            label,
            edit,
            responder,
        } = probe
            .events
            .recv()
            .await
            .expect("server exited before applyEdit")
        {
            assert_eq!(server, probe.server.id());
            assert_eq!(label, None);
            return (edit, responder);
        }
    }
}

async fn cancel_fallback(probe: &mut Probe, action: &Action) -> WorkspaceEdit {
    let connection = probe.connection();
    let command = action.command.clone().unwrap();
    let task = tokio::spawn(async move { command::execute(connection, &command).await });
    let (edit, responder) = pushed_edit(probe).await;
    assert!(!task.is_finished());
    responder.respond(Ok(json!({"applied":false,"failureReason":CANCELLED})));
    assert_eq!(task.await.unwrap().unwrap(), Value::Null);
    edit
}

fn assert_same_edits(raw_body: &Value, pushed: &WorkspaceEdit) {
    let files = raw_body["edits"].as_array().unwrap();
    assert_eq!(pushed.operations.len(), files.len());
    assert!(pushed.annotations.is_empty());
    for file in files {
        let uri = path_to_uri(file["fileName"].as_str().unwrap()).unwrap();
        assert_eq!(
            document_edits(pushed, &uri),
            expected_text_edits(file),
            "{uri}"
        );
    }
}

#[test]
fn initialize_pins_code_action_options_and_refactor_commands() {
    run(async {
        let probe = Probe::start(&sample()).await;
        {
            let wire = probe.wire.lock().unwrap();
            let init = wire
                .iter()
                .find(|(dir, msg)| *dir == Direction::Sent && msg["method"] == "initialize")
                .unwrap();
            let result = wire
                .iter()
                .find(|(dir, msg)| *dir == Direction::Received && msg["id"] == init.1["id"])
                .unwrap();
            let caps = &result.1["result"]["capabilities"];
            assert_eq!(
                caps["codeActionProvider"],
                json!({
                    "codeActionKinds":["source.fixAll.ts", "source.removeUnused.ts", "source.addMissingImports.ts",
                        "quickfix", "source.organizeImports.ts", "source.removeUnusedImports.ts", "source.sortImports.ts", "refactor"],
                    "resolveProvider":true
                })
            );
            let observed: Vec<_> = caps["executeCommandProvider"]["commands"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .filter(|command| {
                    matches!(
                        *command,
                        "_typescript.applyRefactoring" | "typescript.tsserverRequest"
                    )
                })
                .collect();
            assert_eq!(
                observed,
                ["_typescript.applyRefactoring", "typescript.tsserverRequest"]
            );
        }
        probe.stop().await;
    });
}

#[test]
fn enabled_refactors_are_commands_and_disabled_rows_have_reasons() {
    run(async {
        let root = sample();
        let source = Source::read(&root, OPERATIONS);
        let mut probe = Probe::start(&root).await;
        probe.open(&source).await;
        let rows = actions(probe.connection(), &source, &CONSTANT).await;
        let mut enabled = 0;
        let mut disabled = 0;
        for action in rows.iter().filter(|row| {
            row.kind.as_deref().is_some_and(|kind| {
                ["refactor.extract", "refactor.inline", "refactor.rewrite"]
                    .iter()
                    .any(|prefix| kind.starts_with(prefix))
            })
        }) {
            assert!(action.raw.get("data").is_none(), "{}", action.raw);
            assert!(action.raw.get("edit").is_none(), "{}", action.raw);
            if let Some(disabled_row) = action.raw.get("disabled") {
                disabled += 1;
                assert!(
                    disabled_row["reason"]
                        .as_str()
                        .is_some_and(|reason| !reason.is_empty())
                );
                assert!(action.raw.get("command").is_none(), "{}", action.raw);
                continue;
            }
            enabled += 1;
            let args = arguments(action).as_object().unwrap();
            let mut keys = args.keys().map(String::as_str).collect::<Vec<_>>();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "action",
                    "endLine",
                    "endOffset",
                    "file",
                    "refactor",
                    "startLine",
                    "startOffset"
                ]
            );
        }
        assert_eq!((enabled, disabled), (3, 14));
        probe.stop().await;
    });
}

#[test]
fn each_fixture_selection_offers_its_refactor_kind_and_action() {
    run(async {
        let root = sample();
        let mut probe = Probe::start(&root).await;
        probe.baseline(&root).await;
        for case in CASES {
            let source = Source::read(&root, case.file);
            let row = action(probe.connection(), &source, case).await;
            let args = arguments(&row);
            assert_eq!(&args["refactor"], case.refactor);
            assert_eq!(&args["action"], case.action);
            assert_eq!(args["file"], json!(source.path));
            assert!(
                row.raw.get("edit").is_none() && row.raw.get("data").is_none(),
                "{}",
                row.raw
            );
        }
        probe.stop().await;
    });
}

#[test]
fn extract_preview_returns_raw_envelopes_and_post_edit_rename_positions_without_side_effects() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path();
        let source = Source::read(root, OPERATIONS);
        let mut probe = Probe::start(root).await;
        let initial_diagnostics = probe.open(&source).await;
        let before = file_snapshot(root);
        let mark = probe.wire.lock().unwrap().len();
        for (case, placeholder, rename_position) in [
            (CONSTANT, "newLocal", json!({"line":3,"offset":31})),
            (FUNCTION, "newFunction", json!({"line":2,"offset":31})),
            (ALIAS, "NewType", json!({"line":5,"offset":6})),
        ] {
            let row = action(probe.connection(), &source, &case).await;
            let body = preview(probe.connection(), &row).await;
            for file in body["edits"].as_array().unwrap() {
                assert_eq!(file["fileName"], arguments(&row)["file"]);
            }
            assert_eq!(body["renameLocation"], rename_position);
            check_placeholder(&source, &body, placeholder);
        }
        time::sleep(SETTLE).await;
        let mut last_diagnostics = initial_diagnostics.clone();
        while let Ok(event) = probe.events.try_recv() {
            if let Event::Diagnostics(batch) = event
                && batch.uri == source.uri
            {
                last_diagnostics = batch.diagnostics;
            }
        }
        assert_eq!(last_diagnostics, initial_diagnostics);
        assert_eq!(file_snapshot(root), before);
        let pushes = probe.wire.lock().unwrap()[mark..]
            .iter()
            .filter(|(dir, msg)| {
                *dir == Direction::Received
                    && matches!(msg["method"].as_str(), Some(APPLY | RENAME))
            })
            .count();
        assert_eq!(pushes, 0);
        probe.stop().await;
    });
}

#[test]
fn every_refactor_preview_matches_the_edit_pushed_by_a_fresh_server() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path();
        let mut r2 = Probe::start(root).await;
        r2.baseline(root).await;
        for case in CASES {
            let source = Source::read(root, case.file);
            let row = action(r2.connection(), &source, case).await;
            let body = preview(r2.connection(), &row).await;
            let mut r1 = Probe::start(root).await;
            r1.baseline(root).await;
            let edit = cancel_fallback(&mut r1, &row).await;
            assert_same_edits(&body, &edit);
            let delivery =
                code_action::deliver(r2.connection(), &source.uri, &row, Purpose::Preview)
                    .await
                    .unwrap();
            assert_converted_refactor(root, &source, case, &body, &edit, delivery);
            r1.stop().await;
        }
        r2.stop().await;
    });
}

#[test]
fn unicode_and_crlf_refactors_match_the_push_and_place_the_rename_in_edited_text() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path();
        let mut r2 = Probe::start(root).await;
        let mut r1 = Probe::start(root).await;
        for (case, location) in [
            (CONSTANT, json!({"line":3,"offset":31})),
            (
                Case {
                    file: CRLF,
                    needle: "1",
                    ..CONSTANT
                },
                json!({"line":2,"offset":22}),
            ),
        ] {
            let source = Source::read(root, case.file);
            r2.open(&source).await;
            r1.open(&source).await;
            let row = action(r2.connection(), &source, &case).await;
            let body = preview(r2.connection(), &row).await;
            assert_eq!(body["renameLocation"], location);
            check_placeholder(&source, &body, "newLocal");
            assert_same_edits(&body, &cancel_fallback(&mut r1, &row).await);
        }
        r1.stop().await;
        r2.stop().await;
    });
}

#[test]
fn cancelling_a_pushed_edit_returns_null_without_rename_or_error_messages() {
    run(async {
        let copy = copy_fixture();
        let source = Source::read(copy.path(), OPERATIONS);
        let mut probe = Probe::start(copy.path()).await;
        probe.open(&source).await;
        let row = action(probe.connection(), &source, &CONSTANT).await;
        let mark = probe.wire.lock().unwrap().len();
        cancel_fallback(&mut probe, &row).await;
        time::sleep(SETTLE).await;
        {
            let wire = probe.wire.lock().unwrap();
            let unexpected: Vec<_> = wire[mark..]
                .iter()
                .filter(|(dir, msg)| {
                    *dir == Direction::Received
                        && (msg["method"] == RENAME
                            || msg["method"] == "window/showMessage"
                                && matches!(msg["params"]["type"].as_i64(), Some(1 | 2)))
                })
                .collect();
            assert!(unexpected.is_empty(), "{unexpected:?}");
        }
        probe.stop().await;
    });
}

#[test]
fn accepting_an_edit_waits_for_the_rename_reply_in_each_connection_generation() {
    run(async {
        let copy = copy_fixture();
        let source = Source::read(copy.path(), OPERATIONS);
        let mut probe = Probe::start(copy.path()).await;
        for generation in 1..=2 {
            if generation == 2 {
                probe.ready(generation).await;
            }
            probe.open(&source).await;
            let connection = probe.connection();
            let row = action(connection.clone(), &source, &CONSTANT).await;
            let body = preview(connection.clone(), &row).await;
            let command = row.command.unwrap();
            let mark = probe.wire.lock().unwrap().len();
            let router = connection.router.clone();
            let task = tokio::spawn(async move { command::execute(connection, &command).await });
            let (edit, responder) = pushed_edit(&mut probe).await;
            source.change(&router, &edit).await;
            responder.respond(Ok(json!({"applied":true})));
            let rename_id = loop {
                if let Event::RenameRequest {
                    server,
                    uri,
                    position: rename,
                    responder,
                } = probe
                    .events
                    .recv()
                    .await
                    .expect("server exited before rename push")
                {
                    assert_eq!(server, probe.server.id());
                    assert_eq!(uri, source.uri);
                    assert_eq!(rename, position(&body["renameLocation"]));
                    assert!(!task.is_finished());
                    let wire = probe.wire.lock().unwrap();
                    let request = wire[mark..]
                        .iter()
                        .find(|(dir, msg)| *dir == Direction::Received && msg["method"] == RENAME)
                        .unwrap();
                    assert_eq!(
                        request.1["params"],
                        json!({"textDocument":{"uri":source.uri},"position":rename})
                    );
                    assert!(request.1.get("id").is_some());
                    let id = request.1["id"].clone();
                    responder.respond(Ok(Value::Null));
                    break id;
                }
            };
            assert_eq!(task.await.unwrap().unwrap(), Value::Null);
            {
                let wire = probe.wire.lock().unwrap();
                let wire = &wire[mark..];
                let frame = |direction, field, value: &Value| {
                    wire.iter()
                        .position(|(dir, msg)| *dir == direction && msg.get(field) == Some(value))
                        .unwrap()
                };
                let execute = frame(
                    Direction::Sent,
                    "method",
                    &json!("workspace/executeCommand"),
                );
                let change = frame(Direction::Sent, "method", &json!("textDocument/didChange"));
                let rename_request = frame(Direction::Received, "method", &json!(RENAME));
                let rename_reply = wire
                    .iter()
                    .position(|(dir, msg)| {
                        *dir == Direction::Sent
                            && msg["id"] == rename_id
                            && msg["result"].is_null()
                            && msg.get("result").is_some()
                    })
                    .unwrap();
                let execution_reply = wire
                    .iter()
                    .position(|(dir, msg)| {
                        *dir == Direction::Received
                            && msg["id"] == wire[execute].1["id"]
                            && msg.get("result").is_some()
                    })
                    .unwrap();
                assert!(execute < change && change < rename_request);
                assert!(rename_request < rename_reply && rename_reply < execution_reply);
            }
            if generation == 1 {
                assert!(
                    std::process::Command::new("/bin/kill")
                        .arg("-TERM")
                        .arg(probe.connection().process_id.to_string())
                        .status()
                        .unwrap()
                        .success()
                );
            }
        }
        probe.stop().await;
    });
}

#[test]
fn missing_rename_handler_fails_execute_command_after_apply_edit() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path().canonicalize().unwrap();
        let source = Source::read(&root, OPERATIONS);
        // Leave _typescript.rename unregistered. The regular lifecycle test above
        // exercises its registration on both generations.
        let mut child = Command::new(launcher())
            .arg("--stdio")
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (router, mut events) = Router::start(
            child.stdout.take().unwrap(),
            child.stdin.take().unwrap(),
            None,
        );
        router.register_request_handler("window/workDoneProgress/create", |_| Ok(Value::Null));
        let (pushes, mut held) = mpsc::unbounded_channel();
        router.register_deferred_request_handler(
            APPLY,
            Ok(json!({"applied":false})),
            move |params, reply| {
                pushes.send((params, reply)).unwrap();
            },
        );
        let result = router.request("initialize", json!({
            "processId":std::process::id(),"rootUri":path_to_uri(&root).unwrap(),"capabilities":capabilities::client()
        })).await.unwrap();
        router.notify("initialized", json!({})).await.unwrap();
        router
            .notify("workspace/didChangeConfiguration", json!({"settings":{}}))
            .await
            .unwrap();
        source.open(&router).await;
        loop {
            match events.recv().await.unwrap() {
                tempest_lsp::rpc::Event::Notification { method, params }
                    if method == "textDocument/publishDiagnostics"
                        && params["uri"] == source.uri =>
                {
                    break;
                }
                tempest_lsp::rpc::Event::Closed(error) => {
                    panic!("server closed before diagnostics: {error}")
                }
                _ => (),
            }
        }
        let connection = Connection {
            router: router.clone(),
            encoding: Encoding::Utf16,
            generation: 1,
            process_id: child.id().unwrap(),
            capabilities: Arc::new(capabilities::ServerCapabilities::parse(
                &result["capabilities"],
            )),
        };
        let row = action(connection.clone(), &source, &CONSTANT).await;
        let command = row.command.unwrap();
        let task = tokio::spawn(async move { command::execute(connection, &command).await });
        let (params, reply) = held.recv().await.unwrap();
        let edit = tempest_lsp::workspace_edit::parse(&params["edit"]).unwrap();
        source.change(&router, &edit).await;
        reply.respond(Ok(json!({"applied":true})));
        assert_eq!(
            time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap(),
            Err(Error::Remote(ResponseError {
                code: -32601,
                message: "Method not found".into(),
                data: None,
            }))
        );
        router.request("shutdown", Value::Null).await.unwrap();
        router.notify("exit", Value::Null).await.unwrap();
        let status = time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("server kept running after exit");
        assert!(status.success(), "{status}");
    });
}

#[test]
fn file_and_folder_rename_both_update_the_importer() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path();
        let mut probe = Probe::start(root).await;
        probe.baseline(root).await;
        let consumer = Source::read(root, CONSUMER);
        let root_uri = path_to_uri(root).unwrap();
        for (old, new, expected) in [
            (
                OPERATIONS,
                "src/refactor/library/moved.ts",
                "./library/moved.js",
            ),
            (
                "src/refactor/library",
                "src/refactor/moved",
                "./moved/operations.js",
            ),
        ] {
            let renames = [FileRename {
                old_uri: path_to_uri(root.join(old)).unwrap(),
                new_uri: format!("{root_uri}/{new}"),
            }];
            let edit = file_ops::will_rename_files(probe.connection(), &renames)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(edit.operations.len(), 1);
            assert_eq!(
                document_edits(&edit, &consumer.uri),
                [TextEdit {
                    range: consumer.range("./library/operations.js", true),
                    new_text: expected.into(),
                    annotation: None,
                }]
            );
        }
        probe.stop().await;
    });
}

#[test]
fn an_open_importer_sees_a_rewrite_of_an_unopened_dependency_without_a_notification() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path();
        let consumer = Source::read(root, CONSUMER);
        let dependency = Source::read(root, OPERATIONS);
        let mut probe = Probe::start(root).await;
        probe.open(&consumer).await;
        let query = || {
            definition::request(
                probe.connection(),
                consumer.uri.clone(),
                consumer.range("score(3)", false).start,
            )
        };
        assert_eq!(
            query().await.unwrap(),
            [Location {
                uri: dependency.uri.clone(),
                range: dependency.range("score", true),
            }]
        );
        fs::write(
            &dependency.path,
            dependency
                .text
                .replace("function score(", "function archivedScore("),
        )
        .unwrap();
        let updated = time::timeout(Duration::from_secs(3), async {
            loop {
                let targets = query().await.unwrap();
                if targets.iter().all(|target| target.uri != dependency.uri) {
                    break targets;
                }
                time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("definition kept pointing to the rewritten file");
        assert_eq!(
            updated,
            [Location {
                uri: consumer.uri.clone(),
                range: consumer.range("score", true)
            }]
        );
        assert!(
            !probe
                .wire
                .lock()
                .unwrap()
                .iter()
                .any(|(direction, message)| {
                    *direction == Direction::Sent
                        && message["method"] == "workspace/didChangeWatchedFiles"
                })
        );
        probe.stop().await;
    });
}

#[test]
fn prepare_rename_returns_a_bare_identifier_range_and_rename_returns_unversioned_changes() {
    run(async {
        let root = sample();
        let mut probe = Probe::start(&root).await;
        probe.baseline(&root).await;
        let source = Source::read(&root, OPERATIONS);
        let consumer = Source::read(&root, CONSUMER);
        let range = source.range("score", true);
        assert_eq!(
            rename::prepare(probe.connection(), &source.uri, range.start)
                .await
                .unwrap(),
            Some(Prepared::Range(range))
        );
        let mut keyword = source.range("return", false).start;
        keyword.character += 1;
        assert_eq!(
            rename::prepare(probe.connection(), &source.uri, keyword).await,
            Err(Error::Remote(ResponseError {
                code: -32603, message: "Request textDocument/prepareRename failed with message: You cannot rename this element.".into(),
                data: None,
            }))
        );
        let mark = probe.wire.lock().unwrap().len();
        let edit = rename::request(probe.connection(), &source.uri, range.start, "rating")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(edit.operations.len(), 2);
        assert_eq!(
            document_edits(&edit, &source.uri),
            [TextEdit {
                range,
                new_text: "rating".into(),
                annotation: None
            }]
        );
        let call = consumer.range("score(3)", false).start;
        let call = Range {
            start: call,
            end: Position {
                line: call.line,
                character: call.character + "score".len(),
            },
        };
        assert_eq!(
            document_edits(&edit, &consumer.uri),
            [
                TextEdit {
                    range: consumer.range("score", true),
                    new_text: "rating".into(),
                    annotation: None
                },
                TextEdit {
                    range: call,
                    new_text: "rating".into(),
                    annotation: None
                },
            ]
        );
        {
            let wire = probe.wire.lock().unwrap();
            let response = wire[mark..]
                .iter()
                .find(|(dir, msg)| *dir == Direction::Received && msg.get("result").is_some())
                .unwrap();
            let fields = response.1["result"].as_object().unwrap();
            assert_eq!(
                fields.keys().map(String::as_str).collect::<Vec<_>>(),
                ["changes"]
            );
        }
        probe.stop().await;
    });
}

fn assert_converted_refactor(
    root: &Path,
    source: &Source,
    case: &Case,
    body: &Value,
    pushed: &WorkspaceEdit,
    delivery: Delivered,
) {
    let Delivered::Edit {
        edit,
        source: edit_source,
        rename,
        client_followup: None,
    } = delivery
    else {
        panic!("{} did not deliver an edit: {delivery:?}", case.action);
    };
    assert_eq!(edit_source, EditSource::TsserverRequest, "{}", case.action);
    assert_eq!(rename, body.get("renameLocation").map(position));
    assert_eq!(edit.operations.len(), pushed.operations.len());
    assert_eq!(edit.annotations, pushed.annotations);

    let mut edited = BTreeMap::new();
    for file in [OPERATIONS, CONSUMER] {
        let document = Source::read(root, file);
        if !edit.operations.iter().any(
            |operation| matches!(operation, Operation::Edit { uri, .. } if uri == &document.uri),
        ) {
            continue;
        }
        let edits = document_edits(&edit, &document.uri);
        assert_eq!(edits, document_edits(pushed, &document.uri));
        let mut buffer = Buffer::new(&document.text);
        let mut selection = SelectionSet::caret(0);
        Transaction::new(
            changes(&buffer, edits),
            selection.clone(),
            selection.clone(),
        )
        .apply(&mut buffer, &mut selection)
        .unwrap();
        if document.uri == source.uri
            && let Some(rename) = rename
        {
            let identifier = match case.kind {
                "refactor.extract.constant" => "newLocal",
                "refactor.extract.function" => "newFunction",
                "refactor.extract.type" | "refactor.extract.interface" => "NewType",
                kind => panic!("unexpected rename for {kind}"),
            };
            let byte = Encoding::Utf16.byte(&buffer, rename);
            assert!(buffer.to_string()[byte..].starts_with(identifier));
        }
        edited.insert(file, buffer.serialize());
    }
    assert_eq!(edited.len(), edit.operations.len());
    let text = &edited[case.file];
    let expected = match (case.kind, case.action) {
        ("refactor.extract.constant", _) => [
            "const newLocal = base * 2 + 1;",
            "return \"tiếng 😀\".length + (newLocal);",
        ]
        .as_slice(),
        ("refactor.extract.function", "function_scope_0") => [
            "return \"tiếng 😀\".length + (newFunction());",
            "\n    function newFunction() {",
        ]
        .as_slice(),
        ("refactor.extract.function", "function_scope_1") => [
            "return \"tiếng 😀\".length + (newFunction(base));",
            "\nfunction newFunction(base: number) {",
        ]
        .as_slice(),
        ("refactor.extract.type", _) => ["type NewType = {", "profile(value: NewType)"].as_slice(),
        ("refactor.extract.interface", _) => {
            ["interface NewType {", "profile(value: NewType)"].as_slice()
        }
        ("refactor.inline.variable", _) => {
            ["export function movement(distance: number) {\n  return distance * 2 + 1;"].as_slice()
        }
        ("refactor.rewrite.parameters.toDestructured", _) => {
            ["repeatLabel({ label, count }: { label: string; count: number; })"].as_slice()
        }
        ("refactor.rewrite.export.named", _) => {
            assert!(edited[CONSUMER].contains(
                r#"import { repeatLabel, score, defaultExample } from "./library/operations.js";"#
            ));
            ["export function defaultExample()"].as_slice()
        }
        ("refactor.rewrite.export.default", _) => {
            ["export default function namedExample()"].as_slice()
        }
        ("refactor.rewrite.arrow.braces.add", _) => {
            ["arrowExample = (value: number) => {\n    return value + 1;"].as_slice()
        }
        ("refactor.rewrite.arrow.braces.remove", _) => {
            ["arrowBlock = (value: number) => value + 2;"].as_slice()
        }
        ("refactor.rewrite.function.named", _) => {
            ["export function arrowExample(value: number)"].as_slice()
        }
        ("refactor.rewrite.function.anonymous", _) => {
            ["arrowExample = function(value: number)"].as_slice()
        }
        ("refactor.rewrite.function.arrow", _) => {
            ["functionExample = (value: number) => value - 1;"].as_slice()
        }
        ("refactor.rewrite.function.returnType", _) => {
            ["profile(value: { name: string; points: number }): string"].as_slice()
        }
        (kind, action) => panic!("missing expected text for {kind}: {action}"),
    };
    for fragment in expected {
        assert!(
            text.contains(fragment),
            "{}: missing {fragment:?} in {text}",
            case.action
        );
    }
}

mod engine {
    use super::{
        ALIAS, Action, CASES, CONSTANT, CONSUMER, Case, Delivered, EditSource, FUNCTION,
        FileRename, OPERATIONS, Operation, Probe, Purpose, Source, WorkspaceEdit, action, actions,
        arguments, code_action, copy_fixture, file_ops, path_to_uri, rename, run,
    };
    use std::{path::Path, time::Duration};
    use tempest_lsp::{lifecycle::Encoding, rename::Prepared, rpc::Direction};
    use tempest_project::open_file;
    use tempest_ui::state::{
        documents::Documents,
        refactor::{Application, Sources, resolve},
    };

    const LOCAL_CONSTANT: &str = "Extract to constant in enclosing scope";
    const MODULE_CONSTANT: &str = "Extract to constant in module scope";
    const SCOPE_INDEPENDENT_EXPRESSION: &str = "\"tiếng 😀\".length";
    const LOCAL_FUNCTION: &str = "Extract to inner function in function 'score'";
    const MODULE_FUNCTION: &str = "Extract to function in module scope";

    async fn checked_action(probe: &Probe, source: &Source, case: &Case, title: &str) -> Action {
        let row = action(probe.connection(), source, case).await;
        assert_eq!(row.title, title);
        assert!(row.is_supported(), "{}", row.raw);
        row
    }

    async fn deliver(probe: &Probe, source: &Source, row: &Action) -> WorkspaceEdit {
        let delivery = code_action::deliver(probe.connection(), &source.uri, row, Purpose::Apply)
            .await
            .unwrap();
        let Delivered::Edit {
            edit,
            source: edit_source,
            ..
        } = delivery
        else {
            panic!("{} did not deliver an edit: {delivery:?}", row.title);
        };
        assert_eq!(edit_source, EditSource::TsserverRequest, "{}", row.title);
        edit
    }

    fn apply(root: &Path, source: &Source, edit: &WorkspaceEdit, result_path: &Path) {
        let mut documents = Documents::default();
        let id = documents
            .request_open(source.path.clone(), None)
            .unwrap()
            .id;
        documents.complete_open(id, Ok(open_file(&source.path).unwrap()));
        let sources = Sources::capture(&documents, |_| None);
        let plan = resolve(edit, Encoding::Utf16, &sources, root).unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        Application::apply(plan, &mut documents, Duration::ZERO).unwrap();

        let open = documents.get(id).unwrap();
        assert_eq!(open.path, result_path);
        assert!(!open.dirty);
        assert_eq!(
            open.buffer.as_ref().unwrap().serialize(),
            std::fs::read_to_string(result_path).unwrap()
        );
    }

    // TLS omits publishDiagnostics.version. Reopen the applied text in a new
    // connection so a queued pre-edit diagnostic cannot satisfy the check.
    async fn clean_after_apply(root: &Path, operations: &str) {
        let mut probe = Probe::start(root).await;
        for file in [operations, CONSUMER] {
            probe.open(&Source::read(root, file)).await;
        }
        assert!(
            probe.wire.lock().unwrap().iter().any(|(direction, msg)| {
                *direction == Direction::Received
                    && msg["method"] == "$/typescriptVersion"
                    && msg["params"]["version"] == "5.9.3"
                    && msg["params"]["source"] == "workspace"
            }),
            "expected the pinned workspace TypeScript"
        );
        probe.stop().await;
    }

    fn check_text(root: &Path, expected: &[(&str, &str)]) {
        for &(file, fragment) in expected {
            let text = Source::read(root, file).text;
            assert!(
                text.contains(fragment),
                "{file}: missing {fragment:?} in {text}"
            );
        }
    }

    fn refactor(
        case: &Case,
        title: &str,
        alternative_scope: Option<(&'static str, &str)>,
        expected: &[(&str, &str)],
    ) {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, case.file);
            let mut probe = Probe::start(&root).await;
            probe.baseline(&root).await;
            if let Some((name, alternative_title)) = alternative_scope {
                let alternative = Case {
                    action: name,
                    ..*case
                };
                checked_action(&probe, &source, &alternative, alternative_title).await;
            }
            let row = checked_action(&probe, &source, case, title).await;
            let edit = deliver(&probe, &source, &row).await;
            probe.stop().await;

            apply(&root, &source, &edit, &source.path);
            check_text(&root, expected);
            clean_after_apply(&root, OPERATIONS).await;
        });
    }

    fn fixture_case(kind: &str, title: &str) -> &'static Case {
        CASES
            .iter()
            .find(|case| case.kind == kind && case.action == title)
            .unwrap()
    }

    #[test]
    fn extract_variable_uses_the_innermost_scope() {
        // Cmd+Alt+V uses constant_scope_0, even when module scope is available.
        refactor(
            &Case {
                needle: SCOPE_INDEPENDENT_EXPRESSION,
                ..CONSTANT
            },
            LOCAL_CONSTANT,
            Some(("constant_scope_1", MODULE_CONSTANT)),
            &[
                (
                    OPERATIONS,
                    "function score(base: number) {\n    const newLocal = \"tiếng 😀\".length;",
                ),
                (OPERATIONS, "return newLocal + (base * 2 + 1);"),
            ],
        );
    }

    #[test]
    fn extract_constant_uses_the_outermost_scope() {
        refactor(
            &Case {
                needle: SCOPE_INDEPENDENT_EXPRESSION,
                action: "constant_scope_1",
                ..CONSTANT
            },
            MODULE_CONSTANT,
            Some(("constant_scope_0", LOCAL_CONSTANT)),
            &[
                (
                    OPERATIONS,
                    "const newLocal = \"tiếng 😀\".length;\nexport function score",
                ),
                (OPERATIONS, "return newLocal + (base * 2 + 1);"),
            ],
        );
    }

    #[test]
    fn extract_function_applies_the_chosen_scope() {
        refactor(
            &Case {
                action: "function_scope_1",
                ..FUNCTION
            },
            MODULE_FUNCTION,
            Some(("function_scope_0", LOCAL_FUNCTION)),
            &[
                (
                    OPERATIONS,
                    "return \"tiếng 😀\".length + (newFunction(base));",
                ),
                (
                    OPERATIONS,
                    "\nfunction newFunction(base: number) {\n    return base * 2 + 1;",
                ),
            ],
        );
    }

    #[test]
    fn extract_type_alias_replaces_the_literal() {
        refactor(
            &ALIAS,
            "Extract to type alias",
            None,
            &[
                (OPERATIONS, "type NewType = {"),
                (OPERATIONS, "profile(value: NewType)"),
            ],
        );
    }

    #[test]
    fn extract_interface_replaces_the_literal() {
        let title = "Extract to interface";
        refactor(
            fixture_case("refactor.extract.interface", title),
            title,
            None,
            &[
                (OPERATIONS, "interface NewType {"),
                (OPERATIONS, "profile(value: NewType)"),
            ],
        );
    }

    #[test]
    fn inline_variable_removes_the_binding() {
        let title = "Inline variable";
        refactor(
            fixture_case("refactor.inline.variable", title),
            title,
            None,
            &[(
                OPERATIONS,
                "function movement(distance: number) {\n  return distance * 2 + 1;\n}",
            )],
        );
    }

    #[test]
    fn a_function_has_no_inline_action() {
        run(async {
            let root = super::sample();
            let source = Source::read(&root, OPERATIONS);
            let mut probe = Probe::start(&root).await;
            probe.baseline(&root).await;
            let title = "Convert to arrow function";
            let case = fixture_case("refactor.rewrite.function.arrow", title);
            let rows = actions(probe.connection(), &source, case).await;
            assert!(rows.iter().any(|row| {
                row.kind.as_deref() == Some(case.kind)
                    && row.title == title
                    && row.is_supported()
                    && arguments(row)["action"] == case.action
            }));
            assert!(
                rows.iter().all(|row| {
                    !row.kind
                        .as_deref()
                        .is_some_and(|kind| kind.starts_with("refactor.inline.function"))
                        && !row.title.to_ascii_lowercase().contains("inline function")
                }),
                "{rows:#?}"
            );
            probe.stop().await;
        });
    }

    #[test]
    fn default_export_becomes_named_and_updates_the_import() {
        let title = "Convert default export to named export";
        refactor(
            fixture_case("refactor.rewrite.export.named", title),
            title,
            None,
            &[
                (OPERATIONS, "export function defaultExample()"),
                (
                    CONSUMER,
                    r#"import { repeatLabel, score, defaultExample } from "./library/operations.js";"#,
                ),
            ],
        );
    }

    #[test]
    fn named_export_becomes_default() {
        let title = "Convert named export to default export";
        refactor(
            fixture_case("refactor.rewrite.export.default", title),
            title,
            None,
            &[(CONSUMER, "export default function namedExample()")],
        );
    }

    #[test]
    fn parameters_and_call_become_a_destructured_object() {
        let title = "Convert parameters to destructured object";
        refactor(
            fixture_case("refactor.rewrite.parameters.toDestructured", title),
            title,
            None,
            &[
                (
                    OPERATIONS,
                    "repeatLabel({ label, count }: { label: string; count: number; })",
                ),
                (CONSUMER, r#"repeatLabel({ label: "go", count: 2 })"#),
            ],
        );
    }

    #[test]
    fn function_expression_becomes_an_arrow() {
        let title = "Convert to arrow function";
        refactor(
            fixture_case("refactor.rewrite.function.arrow", title),
            title,
            None,
            &[(
                OPERATIONS,
                "functionExample = (value: number) => value - 1;",
            )],
        );
    }

    #[test]
    fn arrow_becomes_a_function_expression() {
        let title = "Convert to anonymous function";
        refactor(
            fixture_case("refactor.rewrite.function.anonymous", title),
            title,
            None,
            &[(
                OPERATIONS,
                "arrowExample = function(value: number) {\n    return value + 1;",
            )],
        );
    }

    #[test]
    fn symbol_rename_applies_to_the_definition_and_importer() {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, OPERATIONS);
            let mut probe = Probe::start(&root).await;
            probe.baseline(&root).await;
            let range = source.range("score", true);
            assert_eq!(
                rename::prepare(probe.connection(), &source.uri, range.start)
                    .await
                    .unwrap(),
                Some(Prepared::Range(range))
            );
            let edit = rename::request(probe.connection(), &source.uri, range.start, "rating")
                .await
                .unwrap()
                .expect("tsserver did not return a symbol rename");
            probe.stop().await;

            assert_eq!(edit.operations.len(), 2);
            apply(&root, &source, &edit, &source.path);
            check_text(
                &root,
                &[
                    (OPERATIONS, "export function rating(base: number)"),
                    (
                        CONSUMER,
                        r#"import defaultExample, { repeatLabel, rating } from "./library/operations.js";"#,
                    ),
                    (CONSUMER, "rating(3)"),
                ],
            );
            clean_after_apply(&root, OPERATIONS).await;
        });
    }

    #[test]
    fn moving_a_file_preserves_the_bom_in_an_unopened_importer() {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, OPERATIONS);
            let importer = root.join(CONSUMER);
            let original = format!("\u{feff}{}", std::fs::read_to_string(&importer).unwrap());
            std::fs::write(&importer, &original).unwrap();
            let destination = source.path.with_file_name("moved.ts");
            let new_uri = format!(
                "{}/moved.ts",
                path_to_uri(destination.parent().unwrap()).unwrap()
            );
            let mut probe = Probe::start(&root).await;
            probe.open(&source).await;
            let mut edit = file_ops::will_rename_files(
                probe.connection(),
                &[FileRename {
                    old_uri: source.uri.clone(),
                    new_uri: new_uri.clone(),
                }],
            )
            .await
            .unwrap()
            .expect("tsserver did not return an import update");
            probe.stop().await;
            edit.operations.push(Operation::Rename {
                old_uri: source.uri.clone(),
                new_uri,
                overwrite: false,
                ignore_if_exists: false,
            });

            let mut documents = Documents::default();
            let sources = Sources::capture(&documents, |_| None);
            let plan = resolve(&edit, Encoding::Utf16, &sources, &root).unwrap();
            assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
            let entry = Application::apply(plan, &mut documents, Duration::ZERO).unwrap();
            assert!(destination.is_file());
            assert_eq!(
                std::fs::read_to_string(&importer).unwrap(),
                original.replace("./library/operations.js", "./library/moved.js")
            );

            let mut history = tempest_ui::state::refactor::WorkspaceHistory::default();
            history.record(entry);
            history
                .replay(
                    &mut documents,
                    tempest_ui::state::refactor::Direction::Undo,
                    false,
                    Duration::ZERO,
                )
                .unwrap();
            assert!(source.path.is_file());
            assert_eq!(std::fs::read(&importer).unwrap(), original.as_bytes());
        });
    }

    #[test]
    fn will_rename_files_applies_the_file_rename_and_import_edit() {
        run(async {
            const MOVED: &str = "src/refactor/library/moved.ts";
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, OPERATIONS);
            let destination = root.join(MOVED);
            let mut probe = Probe::start(&root).await;
            probe.baseline(&root).await;
            let new_uri = format!(
                "{}/moved.ts",
                path_to_uri(destination.parent().unwrap()).unwrap()
            );
            let mut edit = file_ops::will_rename_files(
                probe.connection(),
                &[FileRename {
                    old_uri: source.uri.clone(),
                    new_uri: new_uri.clone(),
                }],
            )
            .await
            .unwrap()
            .expect("tsserver did not return an import update");
            probe.stop().await;

            assert_eq!(edit.operations.len(), 1);
            edit.operations.push(Operation::Rename {
                old_uri: source.uri.clone(),
                new_uri,
                overwrite: false,
                ignore_if_exists: false,
            });
            apply(&root, &source, &edit, &destination);
            assert!(!source.path.exists());
            assert_eq!(Source::read(&root, MOVED).text, source.text);
            check_text(
                &root,
                &[(
                    CONSUMER,
                    r#"import defaultExample, { repeatLabel, score } from "./library/moved.js";"#,
                )],
            );
            clean_after_apply(&root, MOVED).await;
        });
    }
}

#[test]
fn pinned_refactor_new_file_is_staged_until_confirmation() {
    run(async {
        let copy = copy_fixture();
        let root = copy.path().canonicalize().unwrap();
        let file = "src/refactor/move-source.ts";
        let statement = "export function migrated() { return 42; }";
        fs::write(root.join(file), format!("{statement}\n")).unwrap();
        let source = Source::read(&root, file);
        let mut probe = Probe::start(&root).await;
        probe.open(&source).await;
        let row = action(
            probe.connection(),
            &source,
            &Case {
                file,
                needle: statement,
                selection: true,
                kind: "refactor.move.newFile",
                refactor: "Move to a new file",
                action: "Move to a new file",
            },
        )
        .await;
        let body = preview(probe.connection(), &row).await;
        let new_file = body["edits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|edit| {
                edit["fileName"]
                    .as_str()
                    .is_some_and(|path| !Path::new(path).exists())
            })
            .unwrap_or_else(|| panic!("no new target in {body}"));
        let path = PathBuf::from(new_file["fileName"].as_str().unwrap());
        assert!(path.starts_with(&root));
        assert!(!path.exists(), "pull request wrote the destination");

        let connection = probe.connection();
        let uri = source.uri.clone();
        let mut delivery = tokio::spawn(async move {
            code_action::deliver(connection, &uri, &row, Purpose::Apply).await
        });
        let result = match futures::future::select(&mut delivery, Box::pin(pushed_edit(&mut probe)))
            .await
        {
            futures::future::Either::Left((result, _)) => result.unwrap().unwrap(),
            futures::future::Either::Right(((_, responder), delivery)) => {
                let before_confirmation = path.exists();
                responder.respond(Ok(json!({"applied":false,"failureReason":CANCELLED})));
                delivery.await.unwrap().unwrap();
                eprintln!(
                    "Pinned server destination before confirmation: {before_confirmation}; after cancellation: {}",
                    path.exists()
                );
                assert!(
                    !before_confirmation,
                    "Enter created {path:?} before confirmation"
                );
                panic!("expected a staged plan");
            }
        };
        assert!(!path.exists(), "Enter created {path:?} before confirmation");
        let Delivered::Edit {
            edit,
            source: EditSource::TsserverRequest,
            ..
        } = result
        else {
            panic!("expected a staged edit, got {result:?}");
        };
        use tempest_ui::state::{
            documents::Documents,
            refactor::{
                Application, Direction, Preview, Sources, WorkspaceHistory, resolve_with_source,
            },
        };
        let mut documents = Documents::default();
        let plan = resolve_with_source(
            &edit,
            Encoding::Utf16,
            &Sources::default(),
            &root,
            EditSource::TsserverRequest,
        )
        .unwrap();
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        let preview = Preview::new(plan);
        assert!(!path.exists());
        let entry = Application::apply(preview.plan(), &mut documents, Duration::ZERO).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(statement));
        let mut history = WorkspaceHistory::default();
        history.record(entry);
        history
            .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
            .unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&source.path).unwrap(), source.text);
        probe.stop().await;
    });
}

mod move_symbol {
    use super::*;

    const SOURCE: &str = "src/refactor/move-source.ts";
    const USER: &str = "src/refactor/move-user.ts";
    const STATEMENT: &str = "export function migrated() { return 42; }";
    const TYPED: &str = "export function migrated(value: number): number { return value; }";
    const MOVE_FILE: &str = "refactor.move.file";
    const MOVE_NEW_FILE: &str = "refactor.move.newFile";
    const EXISTING: &str = "src/refactor/moved-existing.ts";
    const NEW: &str = "src/refactor/moved-new.ts";
    const JS: &str = "src/util.js";

    fn seed(root: &Path, statement: &str, call: &str) {
        fs::write(root.join(SOURCE), format!("{statement}\n")).unwrap();
        fs::write(
            root.join(USER),
            format!(
                "import {{ migrated }} from './move-source.js';\nexport const result = {call};\n"
            ),
        )
        .unwrap();
        fs::write(root.join(EXISTING), "export const existing = 0;\n").unwrap();
    }

    async fn open(root: &Path, source: &Source, user: &Source) -> Probe {
        let mut probe = Probe::start(root).await;
        probe.open(source).await;
        probe.open(user).await;
        probe
    }

    async fn request(
        probe: &Probe,
        source: &Source,
        needle: &str,
        selection: bool,
        only: &[&str],
        trigger: Trigger,
    ) -> Vec<Action> {
        code_action::request(
            probe.connection(),
            &source.uri,
            source.range(needle, selection),
            &[],
            only,
            trigger,
        )
        .await
        .unwrap()
    }

    fn check_list(needle: &str, selection: bool, only: &[&str], trigger: Trigger) {
        run(async {
            let copy = copy_fixture();
            let root = copy.path();
            seed(root, STATEMENT, "migrated()");
            let source = Source::read(root, SOURCE);
            let probe = open(root, &source, &Source::read(root, USER)).await;
            let rows = request(&probe, &source, needle, selection, only, trigger).await;
            let moves = rows
                .iter()
                .filter_map(|row| {
                    row.kind
                        .as_deref()
                        .filter(|kind| kind.starts_with("refactor.move."))
                        .map(|kind| (kind, row.is_supported()))
                })
                .collect::<Vec<_>>();
            assert_eq!(
                moves,
                [(MOVE_FILE, true), (MOVE_NEW_FILE, true)],
                "{rows:?}"
            );
            probe.stop().await;
        });
    }

    #[test]
    fn a_selected_statement_lists_both_move_refactors() {
        check_list(STATEMENT, true, &["refactor"], Trigger::Invoked);
    }

    #[test]
    fn a_caret_on_the_name_lists_move_to_file() {
        check_list("migrated", false, &["refactor"], Trigger::Invoked);
    }

    #[test]
    fn the_automatic_request_at_a_caret_lists_move_refactors() {
        check_list(
            "migrated",
            false,
            &["quickfix", "refactor"],
            Trigger::Automatic,
        );
    }

    async fn target_action(
        probe: &Probe,
        source: &Source,
        statement: &str,
        target: &Path,
    ) -> Action {
        let rows = request(
            probe,
            source,
            statement,
            true,
            &["refactor"],
            Trigger::Invoked,
        )
        .await;
        let row = rows
            .iter()
            .find(|row| row.kind.as_deref() == Some(MOVE_FILE))
            .unwrap_or_else(|| panic!("move to file was not offered: {rows:?}"));
        code_action::with_move_target(row, target).unwrap()
    }

    async fn check_move(root: &Path, target: &str, is_new: bool) {
        seed(root, STATEMENT, "migrated()");
        let source = Source::read(root, SOURCE);
        let user = Source::read(root, USER);
        let target_uri = format!("{}/{target}", path_to_uri(root).unwrap());
        let target = root.canonicalize().unwrap().join(target);
        assert_eq!(target.exists(), !is_new);
        let original_target = target
            .is_file()
            .then(|| fs::read_to_string(&target).unwrap());
        let probe = open(root, &source, &user).await;
        let row = target_action(&probe, &source, STATEMENT, &target).await;
        let result = code_action::deliver(probe.connection(), &source.uri, &row, Purpose::Apply)
            .await
            .unwrap();
        let Delivered::Edit {
            edit,
            source: EditSource::TsserverRequest,
            rename: None,
            client_followup: None,
        } = result
        else {
            panic!("move did not stage its edits: {result:?}");
        };
        assert_eq!(edit.operations.len(), if is_new { 4 } else { 3 });
        if is_new {
            assert!(matches!(&edit.operations[2..], [
                Operation::Create { uri: create, overwrite: false, ignore_if_exists: false },
                Operation::Edit { uri, .. },
            ] if create == &target_uri && uri == create));
        } else {
            assert!(
                edit.operations
                    .iter()
                    .all(|op| matches!(op, Operation::Edit { .. }))
            );
        }
        let removed = document_edits(&edit, &source.uri);
        assert!(
            removed
                .iter()
                .any(|change| change.new_text.is_empty() && change.range.start != change.range.end)
        );
        let module = target.file_stem().unwrap().to_str().unwrap();
        assert!(document_edits(&edit, &user.uri).iter().any(|change| {
            change
                .new_text
                .contains(&format!("import {{ migrated }} from \"./{module}.js\""))
        }));
        assert!(
            document_edits(&edit, &target_uri)
                .iter()
                .any(|change| change.new_text.contains(STATEMENT))
        );
        assert_eq!(fs::read_to_string(&source.path).unwrap(), source.text);
        assert_eq!(fs::read_to_string(&user.path).unwrap(), user.text);
        assert_eq!(target.exists(), !is_new);
        if let Some(original_target) = original_target {
            assert_eq!(fs::read_to_string(&target).unwrap(), original_target);
        }
        probe.stop().await;
    }

    #[test]
    fn a_target_that_does_not_exist_is_created_by_the_move() {
        run(async { check_move(copy_fixture().path(), NEW, true).await });
    }

    #[test]
    fn an_existing_unopened_target_receives_the_declaration() {
        run(async { check_move(copy_fixture().path(), EXISTING, false).await });
    }

    #[test]
    fn a_typed_move_to_javascript_and_the_servers_target_suggestions() {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            seed(&root, TYPED, "migrated(42)");
            let source = Source::read(&root, SOURCE);
            let probe = open(&root, &source, &Source::read(&root, USER)).await;
            let target = root.join(JS);
            let row = target_action(&probe, &source, TYPED, &target).await;
            let body = preview(probe.connection(), &row).await;
            let target_edit = body["edits"]
                .as_array()
                .unwrap()
                .iter()
                .find(|file| file["fileName"] == json!(target))
                .unwrap_or_else(|| panic!("no JavaScript edit: {body}"));
            assert!(
                expected_text_edits(target_edit)
                    .iter()
                    .any(|edit| edit.new_text.contains(TYPED))
            );

            let args = arguments(&row);
            let suggestions = probe.connection().router.request(
                "workspace/executeCommand",
                json!({"command":"typescript.tsserverRequest","arguments":["getMoveToRefactoringFileSuggestions",{
                    "file":args["file"],"startLine":args["startLine"],"startOffset":args["startOffset"],
                    "endLine":args["endLine"],"endOffset":args["endOffset"]
                }]}),
            ).await.unwrap();
            assert_eq!(suggestions["success"], true, "{suggestions}");
            let files = suggestions["body"]["files"].as_array().unwrap();
            assert!(files.contains(&json!(root.join(EXISTING))), "{suggestions}");
            assert!(
                files
                    .iter()
                    .all(|path| path.as_str().is_some_and(|path| path.ends_with(".ts"))),
                "{suggestions}"
            );
            probe.stop().await;
        });
    }

    #[test]
    fn an_existing_canonical_target_is_used_through_a_symlinked_root() {
        run(async {
            let copy = copy_fixture();
            let parent = tempfile::tempdir().unwrap();
            let root = parent.path().join("project");
            std::os::unix::fs::symlink(copy.path(), &root).unwrap();
            check_move(&root, EXISTING, false).await;
        });
    }

    #[test]
    fn a_symlink_spelled_document_is_refused_with_a_canonical_target() {
        run(async {
            let copy = copy_fixture();
            let parent = tempfile::tempdir().unwrap();
            let root = parent.path().join("project");
            std::os::unix::fs::symlink(copy.path(), &root).unwrap();
            seed(&root, STATEMENT, "migrated()");
            let aliased = |file| {
                let mut source = Source::read(&root, file);
                source.uri = format!("{}/project/{file}", path_to_uri(parent.path()).unwrap());
                source
            };
            let source = aliased(SOURCE);
            let probe = open(&root, &source, &aliased(USER)).await;
            let target = root.join(EXISTING).canonicalize().unwrap();
            let row = target_action(&probe, &source, STATEMENT, &target).await;
            assert_eq!(
                code_action::deliver(probe.connection(), &source.uri, &row, Purpose::Apply).await,
                Err(Error::Protocol(
                    "Cannot move statements to the selected file".into()
                ))
            );
            probe.stop().await;
        });
    }
}

mod move_symbol_workflow {
    use super::*;
    use tempest_ui::state::{
        documents::Documents,
        move_symbol::{Moved, conflict, prepare_delivery},
        refactor::{
            Application, Direction, FsOp, Preview, Sources, WorkspaceHistory, resolve_with_source,
        },
    };

    const SHAPES: &str = "src/edit-assist/shapes.ts";
    const GEOMETRY: &str = "src/edit-assist/geometry.ts";
    const USAGE: &str = "src/edit-assist/usage.ts";
    const DESTINATION: &str = "src/edit-assist/measurements.ts";
    const EXISTING: &str = "export const measurementUnit = 'cm';\n";
    const MOVED: &str =
        "export function area(width: number, height: number) {\n    return width * height;\n}\n";

    async fn open(root: &Path, source: &Source) -> Probe {
        let mut probe = Probe::start(root).await;
        probe.open(source).await;
        probe
    }

    async fn action(probe: &Probe, source: &Source) -> Action {
        code_action::request(
            probe.connection(),
            &source.uri,
            source.range("area", false),
            &[],
            &["refactor"],
            Trigger::Invoked,
        )
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.kind.as_deref() == Some("refactor.move.file"))
        .unwrap()
    }

    async fn preview(root: &Path, probe: &Probe, source: &Source, target: &Path) -> Preview {
        let action = code_action::with_move_target(&action(probe, source).await, target).unwrap();
        let Delivered::Edit {
            edit,
            source: EditSource::TsserverRequest,
            ..
        } = prepare_delivery(
            code_action::deliver(probe.connection(), &source.uri, &action, Purpose::Preview)
                .await
                .unwrap(),
        )
        else {
            panic!("expected a pulled workspace edit");
        };
        let plan = resolve_with_source(
            &edit,
            Encoding::Utf16,
            &Sources::default(),
            root,
            EditSource::TsserverRequest,
        )
        .unwrap_or_else(|error| panic!("{error}: {edit:#?}"));
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        let expected = [&source.path, &root.join(USAGE), &target.to_owned()];
        assert_eq!(plan.files.len(), expected.len(), "{:?}", plan.files);
        for path in expected {
            assert!(
                plan.files.iter().any(|file| file.key.path() == path),
                "{path:?}"
            );
        }
        let mut preview = Preview::new(plan);
        for file in 0..expected.len() {
            assert!(preview.diff(file).is_some());
        }
        preview
    }

    #[test]
    fn moving_a_function_to_an_existing_file_updates_the_consumer_import() {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, SHAPES);
            let destination = root.join(DESTINATION);
            fs::write(&destination, EXISTING).unwrap();
            let probe = open(&root, &source).await;
            let preview = preview(&root, &probe, &source, &destination).await;
            assert!(preview.plan().ops.is_empty());
            assert_eq!(fs::read_to_string(&destination).unwrap(), EXISTING);
            let consumer = Source::read(&root, USAGE);
            let changes = preview
                .plan()
                .files
                .into_iter()
                .find(|file| file.key.path() == consumer.path)
                .unwrap()
                .changes;
            assert!(
                changes
                    .iter()
                    .any(|change| change.text().contains("./measurements.js")),
                "{changes:?}"
            );
            assert!(consumer.text.contains("./shapes.js"));
            probe.stop().await;
        });
    }

    async fn apply_and_undo(create: bool) {
        let copy = copy_fixture();
        let root = copy.path().canonicalize().unwrap();
        let source = Source::read(&root, SHAPES);
        let consumer = Source::read(&root, USAGE);
        let destination = root.join(DESTINATION);
        if !create {
            fs::write(&destination, EXISTING).unwrap();
        }
        let probe = open(&root, &source).await;
        let preview = preview(&root, &probe, &source, &destination).await;
        assert_eq!(destination.exists(), !create);
        assert_eq!(fs::read_to_string(&source.path).unwrap(), source.text);
        assert_eq!(fs::read_to_string(&consumer.path).unwrap(), consumer.text);
        let plan = preview.plan();
        if create {
            assert_eq!(
                plan.ops,
                [FsOp::Create {
                    path: destination.clone()
                }]
            );
        } else {
            assert!(plan.ops.is_empty());
        }
        let mut documents = Documents::default();
        let mut history = WorkspaceHistory::default();
        history.record(Application::apply(plan, &mut documents, Duration::ZERO).unwrap());
        assert!(
            !fs::read_to_string(&source.path)
                .unwrap()
                .contains("function area")
        );
        assert_eq!(
            fs::read_to_string(&consumer.path).unwrap(),
            consumer.text.replace("./shapes.js", "./measurements.js"),
        );
        let after = fs::read_to_string(&destination).unwrap();
        assert!(after.contains(MOVED), "{after}");
        if !create {
            assert!(after.contains(EXISTING.trim()));
        }
        history
            .replay(&mut documents, Direction::Undo, false, Duration::ZERO)
            .unwrap();
        assert_eq!(fs::read_to_string(&source.path).unwrap(), source.text);
        assert_eq!(fs::read_to_string(&consumer.path).unwrap(), consumer.text);
        if create {
            assert!(!destination.exists());
        } else {
            assert_eq!(fs::read_to_string(&destination).unwrap(), EXISTING);
        }
        probe.stop().await;
    }

    #[test]
    fn applying_the_move_and_undoing_it_restores_every_file() {
        run(apply_and_undo(false));
    }

    #[test]
    fn moving_to_a_new_path_creates_the_file_and_undo_removes_it() {
        run(apply_and_undo(true));
    }

    #[test]
    fn a_target_that_already_declares_the_name_is_caught_before_the_request() {
        run(async {
            let copy = copy_fixture();
            let root = copy.path().canonicalize().unwrap();
            let source = Source::read(&root, SHAPES);
            let destination = Source::read(&root, GEOMETRY);
            let probe = open(&root, &source).await;
            assert!(action(&probe, &source).await.is_supported());
            let caret = source.text.find("area").unwrap();
            let moved =
                Moved::scan(&source.path, &Buffer::new(&source.text), None, caret..caret).unwrap();
            let buffer = Buffer::new(&destination.text);
            let language = tempest_syntax::language_for_path(&destination.path).unwrap();
            let tree = tempest_syntax::SyntaxState::new(language, &buffer).unwrap();
            let target = tempest_syntax::top_level::scan(&tree.snapshot(), &buffer);
            assert_eq!(
                conflict(
                    &moved,
                    &target,
                    &source.path,
                    &destination.path,
                    Path::new(GEOMETRY)
                )
                .as_deref(),
                Some("area is already declared in src/edit-assist/geometry.ts"),
            );
            assert!(
                !probe
                    .wire
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(_, message)| { message["method"] == "workspace/executeCommand" })
            );
            probe.stop().await;
        });
    }
}

#[test]
fn invoked_move_is_ineligible_at_a_local_name_even_when_typescript_offers_it() {
    use tempest_ui::state::move_symbol::{Moved, retain_eligible_actions};

    fn is_move(action: &code_action::Action) -> bool {
        matches!(
            action.kind.as_deref(),
            Some("refactor.move.file" | "refactor.move.newFile")
        )
    }

    run(async {
        let copy = copy_fixture();
        let root = copy.path().canonicalize().unwrap();
        let file = "src/edit-assist/nested.ts";
        fs::write(
            root.join(file),
            "export function outer() { const local = 1; return local; }\n",
        )
        .unwrap();
        let source = Source::read(&root, file);
        let mut probe = Probe::start(&root).await;
        probe.open(&source).await;
        let mut actions = code_action::request(
            probe.connection(),
            &source.uri,
            source.range("local", false),
            &[],
            &["refactor"],
            Trigger::Invoked,
        )
        .await
        .unwrap();
        assert!(actions.iter().any(is_move), "{actions:?}");
        probe.stop().await;

        let caret = source.text.find("local").unwrap();
        let buffer = Buffer::new(&source.text);
        retain_eligible_actions(&mut actions, || {
            Moved::scan(&source.path, &buffer, None, caret..caret).is_some()
        });
        assert!(!actions.iter().any(is_move), "{actions:?}");
    });
}

#[test]
fn move_symbol_is_offered_at_the_name_end_and_for_an_exact_name_selection() {
    use tempest_ui::state::move_symbol::{Moved, retain_eligible_actions};

    run(async {
        let copy = copy_fixture();
        let root = copy.path().canonicalize().unwrap();
        let file = "src/edit-assist/name-range.ts";
        fs::write(root.join(file), "export function outer() {}\n").unwrap();
        let source = Source::read(&root, file);
        let mut probe = Probe::start(&root).await;
        probe.open(&source).await;
        let buffer = Buffer::new(&source.text);
        let start = source.text.find("outer").unwrap();
        let end = start + "outer".len();
        let mut offered = Vec::new();
        for range in [end..end, start..end] {
            let mut actions = code_action::request(
                probe.connection(),
                &source.uri,
                Range {
                    start: Encoding::Utf16.position(&buffer, range.start),
                    end: Encoding::Utf16.position(&buffer, range.end),
                },
                &[],
                &["refactor"],
                Trigger::Invoked,
            )
            .await
            .unwrap();
            let has_move = |actions: &[code_action::Action]| {
                actions.iter().any(|action| {
                    matches!(
                        action.kind.as_deref(),
                        Some("refactor.move.file" | "refactor.move.newFile")
                    )
                })
            };
            assert!(
                has_move(&actions),
                "TypeScript did not offer Move at {range:?}"
            );
            retain_eligible_actions(&mut actions, || {
                Moved::scan(&source.path, &buffer, None, range).is_some()
            });
            offered.push(has_move(&actions));
        }
        probe.stop().await;
        assert_eq!(offered, [true, true]);
    });
}
