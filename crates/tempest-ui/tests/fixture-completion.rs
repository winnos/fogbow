//! Completion contracts exercised through the pinned project-local server.
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tempest_lsp::{
    completion::{self, Item, List, Trigger},
    diagnostics::Diagnostic,
    lifecycle::{Connection, State},
    sync::{Position, Range, key_to_uri},
};
use tempest_project::DocumentKey;
use tempest_text::{Buffer, Change, SelectionSet, Transaction};
use tempest_ui::state::lsp::{Command, Environment, Event, Session};
use tokio::sync::mpsc;

const USES: &str = include_str!("../../../fixtures/ts-sample/src/completion/uses-format.ts");
const VIEW: &str = include_str!("../../../fixtures/ts-sample/src/completion/view.tsx");
const FORMAT: &str = include_str!("../../../fixtures/ts-sample/src/completion/format.ts");
const SNIPPET: &str = "format(${1:value}, ${2:options})$0";
static SERVER: Mutex<()> = Mutex::new(());

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}
fn run(future: impl Future<Output = ()>) {
    let _server = SERVER.lock().unwrap_or_else(|error| error.into_inner());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(90), future)
                .await
                .expect("pinned completion server timed out");
        });
}
struct Fixture {
    session: Session,
    events: mpsc::UnboundedReceiver<Event>,
    connection: Connection,
    key: DocumentKey,
    uri: String,
    buffer: Buffer,
    version: u64,
    initial_diagnostics: Option<Vec<Diagnostic>>,
}
impl Fixture {
    async fn start(root: PathBuf, path: PathBuf, text: &str) -> Self {
        let language = if path.extension().unwrap() == "tsx" {
            "typescriptreact"
        } else {
            "typescript"
        };
        let mut fixture = Self::open(root, path, text, language).await;
        // Ready/Synced precedes semantic project loading; diagnostics are its barrier.
        fixture.initial_diagnostics = Some(fixture.diagnostics().await);
        fixture
    }
    async fn open(root: PathBuf, path: PathBuf, text: &str, language: &str) -> Self {
        let bin = sample().join("node_modules/.bin");
        assert!(
            bin.join("typescript-language-server").is_file(),
            "Run fixtures/ts-sample/prepare.sh first"
        );
        let environment = Environment {
            path: std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            )))
            .unwrap(),
            ..Default::default()
        };
        let key = DocumentKey::new(path).unwrap();
        let uri = key_to_uri(&key).unwrap();
        let buffer = Buffer::new(text);
        let (session, mut events) = Session::start(root, true, environment);
        session.send(Command::Open {
            key: key.clone(),
            language: language.into(),
            buffer: buffer.snapshot(),
            version: 0,
        });
        let mut connection = None;
        let mut synced = false;
        while connection.is_none() || !synced {
            match events.recv().await.expect("completion session ended") {
                Event::State {
                    connection: Some(ready),
                    ..
                } => connection = Some(ready),
                Event::State {
                    state: State::Stopped(reason) | State::NotFound(reason),
                    ..
                } => panic!("{reason}"),
                Event::Synced {
                    key: received,
                    local: 0,
                    ..
                } if received == key => synced = true,
                Event::Error(error) => panic!("{error}"),
                _ => (),
            }
        }
        Self {
            session,
            events,
            connection: connection.unwrap(),
            key,
            uri,
            buffer,
            version: 0,
            initial_diagnostics: None,
        }
    }
    async fn source(name: &str, text: &str) -> Self {
        let root = sample();
        let path = root.join("src/completion").join(name);
        Self::start(root, path, text).await
    }
    async fn request(&self, byte: usize, trigger: Trigger) -> List {
        completion::request(
            self.connection.clone(),
            self.uri.clone(),
            self.connection.encoding.position(&self.buffer, byte),
            trigger,
        )
        .await
        .unwrap()
    }
    async fn resolve(&self, item: &Item) -> Item {
        let resolved = completion::resolve(self.connection.clone(), &item.raw)
            .await
            .unwrap();
        println!("list item: {}\nresolved item: {}", item.raw, resolved.raw);
        resolved
    }
    async fn change(&mut self, text: &str) {
        self.initial_diagnostics = None;
        let mut selections = SelectionSet::caret(0);
        let record = Transaction::new(
            vec![Change::new(0..self.buffer.len_bytes(), text)],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut self.buffer, &mut selections)
        .unwrap();
        self.version += 1;
        self.session.send(Command::Change {
            key: self.key.clone(),
            records: vec![record],
            version: self.version,
        });
        loop {
            match self.events.recv().await.unwrap() {
                Event::Synced { key, local, .. } if key == self.key && local == self.version => {
                    break;
                }
                Event::Error(error) => panic!("{error}"),
                _ => (),
            }
        }
    }
    async fn diagnostics(&mut self) -> Vec<Diagnostic> {
        if let Some(diagnostics) = self.initial_diagnostics.take() {
            return diagnostics;
        }
        loop {
            match self.events.recv().await.unwrap() {
                Event::Diagnostics {
                    key, local, batch, ..
                } if key == self.key && local == self.version => return batch.diagnostics,
                Event::Error(error) => panic!("{error}"),
                _ => (),
            }
        }
    }
}

fn private_jsx_project(source: &str) -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"allowJs":true,"checkJs":true,"jsx":"preserve"}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(sample().join("node_modules"), root.join("node_modules")).unwrap();
    std::fs::write(root.join("view.jsx"), source).unwrap();
    (project, root)
}

#[test]
fn jsx_tag_and_attribute_completion_answer_in_a_jsx_file() {
    run(async {
        let source = "/** @param {{ title: string }} props */\n\
                      function Panel({ title }) {\n    return <h1>{title}</h1>;\n}\n\
                      export const tag = <Pa />;\n\
                      export const attribute = <Panel ti />;\n";
        let (_project, root) = private_jsx_project(source);
        let path = root.join("view.jsx");
        let language = tempest_syntax::language_for_path(&path)
            .unwrap()
            .lsp_language_id;
        let fixture = Fixture::open(root, path, source, language).await;
        let tag = source.find("<Pa />").unwrap() + "<Pa".len();
        let attribute = source.find("<Panel ti").unwrap() + "<Panel ti".len();
        let panel = named(&fixture.request(tag, Trigger::Invoked).await, "Panel");
        let title = named(&fixture.request(attribute, Trigger::Invoked).await, "title");
        println!(
            "JSX didOpen languageId={language}; tag={}; attribute={}",
            panel.raw, title.raw
        );
        fixture.session.shutdown().await;
    });
}

fn unimported_source() -> (String, usize) {
    let source = USES.replace("import { format } from \"./format.js\";\n\n", "");
    let start = source.find("format(value, options)").unwrap();
    (
        source.replacen("format(value, options)", "for", 1),
        start + 3,
    )
}
fn local_source() -> (String, usize) {
    let source = format!("{FORMAT}\nfor");
    let byte = source.len();
    (source, byte)
}
fn named(list: &List, label: &str) -> Item {
    list.items
        .iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| {
            panic!(
                "missing {label}; labels: {:?}",
                list.items
                    .iter()
                    .map(|item| &item.label)
                    .collect::<Vec<_>>()
            )
        })
        .clone()
}

#[test]
fn member_completion_after_a_dot_lists_the_members() {
    run(async {
        let text = format!("{USES}\nlengths.");
        let fixture = Fixture::source("uses-format.ts", &text).await;
        let list = fixture.request(text.len(), Trigger::Character('.')).await;
        assert_eq!(
            list.items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["characters", "words"]
        );
        fixture.session.shutdown().await;
    });
}
#[test]
fn resolving_a_function_gives_a_snippet_with_parameter_placeholders() {
    run(async {
        let (text, byte) = local_source();
        let fixture = Fixture::source("format.ts", &text).await;
        let item = named(&fixture.request(byte, Trigger::Invoked).await, "format");
        let resolved = fixture.resolve(&item).await;
        assert!(resolved.snippet);
        assert_eq!(resolved.insert, SNIPPET);
        assert_eq!(resolved.raw["insertText"], SNIPPET);
        fixture.session.shutdown().await;
    });
}
#[test]
fn resolving_an_unimported_export_gives_an_import_additional_text_edit() {
    run(async {
        let (text, byte) = unimported_source();
        let mut fixture = Fixture::source("uses-format.ts", &text).await;
        let item = named(&fixture.request(byte, Trigger::Invoked).await, "format");
        let resolved = fixture.resolve(&item).await;
        assert_eq!(resolved.additional.len(), 1);
        let (range, import) = &resolved.additional[0];
        println!("import target: {range:?}; exact new text: {import:?}");
        assert_eq!(
            range.start,
            Position {
                line: 0,
                character: 0
            }
        );
        assert_eq!(range.end, range.start);
        assert_eq!(import, "import { format } from \"./format\";\n\n");
        assert_eq!(resolved.insert, SNIPPET);
        let mut accepted = text.clone();
        let range = item
            .edit
            .as_ref()
            .map(|(range, _)| *range)
            .unwrap_or(Range {
                start: fixture
                    .connection
                    .encoding
                    .position(&fixture.buffer, byte - 3),
                end: fixture.connection.encoding.position(&fixture.buffer, byte),
            });
        let main = resolved
            .edit
            .as_ref()
            .map(|(_, text)| text)
            .unwrap_or(&resolved.insert);
        assert_eq!(main, SNIPPET);
        // Expand this pinned snippet's two arguments in a disposable buffer.
        let main = main
            .replace("${1:value}", "value")
            .replace("${2:options}", "options")
            .replace("$0", "");
        let mut edits = resolved
            .additional
            .iter()
            .map(|(range, text)| (*range, text.clone()))
            .collect::<Vec<_>>();
        edits.push((range, main));
        edits.sort_by_key(|(range, _)| {
            std::cmp::Reverse(
                fixture
                    .connection
                    .encoding
                    .byte(&fixture.buffer, range.start),
            )
        });
        for (range, text) in edits {
            accepted.replace_range(
                fixture
                    .connection
                    .encoding
                    .byte(&fixture.buffer, range.start)
                    ..fixture.connection.encoding.byte(&fixture.buffer, range.end),
                &text,
            );
        }
        assert_eq!(accepted, USES.replacen("./format.js", "./format", 1));
        fixture.change(&accepted).await;
        let diagnostics = fixture.diagnostics().await;
        println!("accepted import diagnostics: {diagnostics:?}");
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity != Some(1))
        );
        fixture.session.shutdown().await;
    });
}
#[test]
fn the_raw_item_names_its_request_position() {
    run(async {
        let (text, byte) = local_source();
        let fixture = Fixture::source("format.ts", &text).await;
        let position = fixture.connection.encoding.position(&fixture.buffer, byte);
        let item = named(&fixture.request(byte, Trigger::Invoked).await, "format");
        let raw = item.raw.clone();
        let resolved = fixture.resolve(&item).await;
        // The server's opaque cache handle expands to its original request context on resolve.
        assert!(raw["data"]["cacheId"].is_u64());
        assert_eq!(resolved.raw["data"]["line"], position.line + 1);
        assert_eq!(resolved.raw["data"]["offset"], position.character + 1);
        assert_eq!(
            resolved.raw["data"]["file"],
            fixture.key.path().to_str().unwrap()
        );
        assert_eq!(item.raw, raw);
        fixture.session.shutdown().await;
    });
}
#[test]
fn a_resolve_answer_keeps_or_reports_its_edit_range() {
    run(async {
        let (text, byte) = local_source();
        let fixture = Fixture::source("format.ts", &text).await;
        let item = named(&fixture.request(byte, Trigger::Invoked).await, "format");
        let resolved = fixture.resolve(&item).await;
        let list_range = item.edit.as_ref().map(|(range, _)| range);
        let resolved_range = resolved.edit.as_ref().map(|(range, _)| range);
        println!(
            "completion edit range: list={list_range:?}, resolved={resolved_range:?}, changed={}",
            list_range != resolved_range
        );
        assert_eq!(resolved.label, item.label);
        fixture.session.shutdown().await;
    });
}
#[test]
fn tsx_attribute_and_tag_completion_answer_in_a_tsx_file() {
    run(async {
        let mut fixture = Fixture::source("view.tsx", VIEW).await;
        let diagnostics = fixture.diagnostics().await;
        println!("TSX fixture diagnostics: {diagnostics:?}");
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity != Some(1))
        );
        let attribute = VIEW.replace("title=\"Tempest\" count={1}", "tit");
        let byte = attribute.find("<Card tit").unwrap() + "<Card tit".len();
        fixture.change(&attribute).await;
        let title = named(&fixture.request(byte, Trigger::Invoked).await, "title");
        println!("TSX attribute: {}", title.raw);
        assert_eq!(title.kind, 5);
        let tag = VIEW.replace("<Card ", "<Car ");
        let byte = tag.find("<Car ").unwrap() + "<Car".len();
        fixture.change(&tag).await;
        named(&fixture.request(byte, Trigger::Invoked).await, "Card");
        fixture.session.shutdown().await;
    });
}
#[test]
fn the_global_list_in_checker_ts_has_at_least_1000_items() {
    run(async {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/large/TypeScript");
        let path = root.join("src/compiler/checker.ts");
        if !path.is_file() {
            println!("NOT RUN: large fixture absent");
            return;
        }
        let opened = tempest_project::open_file(&path).unwrap();
        let mut text = opened.buffer.to_string();
        let byte = text
            .split_inclusive('\n')
            .take(1480)
            .map(str::len)
            .sum::<usize>();
        assert!(text[byte..].starts_with('\n'));
        text.insert(byte, 'a');
        let fixture = Fixture::start(root.canonicalize().unwrap(), path, &text).await;
        let list = fixture.request(byte + 1, Trigger::Invoked).await;
        println!(
            "checker.ts:1481 seed=a underlying items={} incomplete={}",
            list.items.len(),
            list.incomplete
        );
        assert!(list.items.len() >= 1000);
        fixture.session.shutdown().await;
    });
}

#[test]
fn auto_import_against_the_project_server() {
    run(async {
        use tempest_ui::state::{
            completion,
            completion_accept::AcceptItem,
            documents::Documents,
            lsp::{Answer, Query},
            requests::{Anchor, Current},
        };
        let (text, byte) = unimported_source();
        let mut fixture = Fixture::source("uses-format.ts", &text).await;
        let (reply, incoming) = tokio::sync::oneshot::channel();
        fixture.session.send(Command::Request {
            key: Some(fixture.key.clone()),
            version: fixture.version,
            generation: fixture.connection.generation,
            query: Query::Completion {
                byte,
                trigger: Trigger::Invoked,
            },
            reply,
        });
        let Answer::Completion(answer) = incoming.await.unwrap().unwrap() else {
            panic!("expected completion answer");
        };
        let mut documents = Documents::default();
        let opened = documents
            .request_open(fixture.key.path().to_owned(), None)
            .unwrap();
        let doc = documents.get_mut(opened.id).unwrap();
        doc.buffer = Some(fixture.buffer.snapshot());
        doc.selections = SelectionSet::caret(byte);
        let current = Current {
            session: 1,
            generation: Some(fixture.connection.generation),
            document: Some(doc.id),
            version: doc.version,
            anchor: Anchor::Selections(doc.selections.clone()),
        };
        let request = doc.completion.begin(&current, byte - 3, byte, true);
        let list = completion::List::prepare(doc.completion.next_list_id(), &request, answer);
        let index = list
            .payload
            .iter()
            .position(|item| item.label == "format")
            .unwrap() as u32;
        let item = AcceptItem::from_list(&list, index).unwrap();
        let (reply, incoming) = tokio::sync::oneshot::channel();
        fixture.session.send(Command::Request {
            key: Some(fixture.key.clone()),
            version: fixture.version,
            generation: fixture.connection.generation,
            query: Query::Resolve {
                raw: item.payload.raw.clone(),
                identity: item.identity,
            },
            reply,
        });
        let Answer::Resolved(answer) = incoming.await.unwrap().unwrap() else {
            panic!("expected resolved answer");
        };
        assert_eq!(answer.text.as_ref().unwrap(), &(SNIPPET.into(), true));
        assert_eq!(
            answer.additional,
            completion::Additional::Valid(vec![(
                0..0,
                "import { format } from \"./format\";\n\n".into()
            )])
        );
        doc.hold_pending_accept(
            item,
            completion::ResolveState::NotRequested,
            Duration::ZERO,
            true,
        )
        .unwrap();
        assert!(doc.feed_pending_resolve(answer));
        let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
        assert!(!accepted.unresolved);
        let accepted = doc.buffer.as_ref().unwrap().serialize();
        assert_eq!(accepted, USES.replacen("./format.js", "./format", 1));
        assert_eq!(
            accepted.lines().next(),
            Some("import { format } from \"./format\";")
        );
        assert!(accepted.contains("export const formatted = format(value, options);"));
        doc.apply(
            tempest_ui::state::documents::DocumentEdit::Undo,
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), text);
        fixture.change(&accepted).await;
        let diagnostics = fixture.diagnostics().await;
        assert!(
            diagnostics.iter().all(|d| d.severity != Some(1)),
            "{diagnostics:?}"
        );
        fixture.session.shutdown().await;
    });
}

async fn accept_tsx_completion(
    fixture: &Fixture,
    byte: usize,
    label: &str,
) -> tempest_ui::state::documents::Document {
    use tempest_ui::state::{
        completion::{self, ResolveState},
        completion_accept::AcceptItem,
        documents::Documents,
        lsp::{Answer, Query},
        requests::{Anchor, Current},
    };
    let (reply, incoming) = tokio::sync::oneshot::channel();
    fixture.session.send(Command::Request {
        key: Some(fixture.key.clone()),
        version: fixture.version,
        generation: fixture.connection.generation,
        query: Query::Completion {
            byte,
            trigger: Trigger::Invoked,
        },
        reply,
    });
    let Answer::Completion(answer) = incoming.await.unwrap().unwrap() else {
        panic!("expected TSX completion answer");
    };
    let mut documents = Documents::default();
    let opened = documents
        .request_open(fixture.key.path().to_owned(), None)
        .unwrap();
    let mut doc = documents.tabs.remove(0);
    assert_eq!(doc.id, opened.id);
    doc.buffer = Some(fixture.buffer.snapshot());
    doc.version = fixture.version;
    doc.selections = SelectionSet::caret(byte);
    let current = Current {
        session: 1,
        generation: Some(fixture.connection.generation),
        document: Some(doc.id),
        version: doc.version,
        anchor: Anchor::Selections(doc.selections.clone()),
    };
    let start = completion::word_start(doc.buffer.as_ref().unwrap(), byte).unwrap();
    let request = doc.completion.begin(&current, start, byte, true);
    let list = completion::List::prepare(doc.completion.next_list_id(), &request, answer);
    let index = list
        .payload
        .iter()
        .position(|item| item.label == label)
        .unwrap() as u32;
    let item = AcceptItem::from_list(&list, index).unwrap();
    let (reply, incoming) = tokio::sync::oneshot::channel();
    fixture.session.send(Command::Request {
        key: Some(fixture.key.clone()),
        version: fixture.version,
        generation: fixture.connection.generation,
        query: Query::Resolve {
            raw: item.payload.raw.clone(),
            identity: item.identity,
        },
        reply,
    });
    let Answer::Resolved(answer) = incoming.await.unwrap().unwrap() else {
        panic!("expected TSX resolved answer");
    };
    println!("resolved TSX {label}: {answer:?}");
    doc.hold_pending_accept(item, ResolveState::Resolved(answer), Duration::ZERO, true)
        .unwrap();
    let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
    assert!(!accepted.unresolved);
    assert!(accepted.warnings.is_empty(), "{:?}", accepted.warnings);
    doc
}

fn tsx_attribute_source() -> (String, usize) {
    let source = VIEW.replace("title=\"Tempest\"", "tit");
    let byte = source.find("<Card tit").unwrap() + "<Card tit".len();
    (source, byte)
}

#[gpui::test]
fn tsx_attribute_completion_accepts_and_its_snippet_steps(cx: &mut gpui::TestAppContext) {
    use gpui::{App, EntityInputHandler, VisualTestContext, Window};
    use tempest_ui::{
        actions,
        foundation::Foundation,
        state::theme::Appearance,
        theme_adapter::{self, ThemeAdapter},
    };

    fn wait_for(
        visual: &mut VisualTestContext,
        condition: &str,
        mut ready: impl FnMut(&mut Window, &mut App) -> bool,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            visual.update(|window, app| window.simulate_next_frame(app));
            visual.run_until_parked();
            if visual.update(&mut ready) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {condition}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    let _server = SERVER.lock().unwrap_or_else(|error| error.into_inner());
    let trust = tempfile::tempdir().unwrap();
    let root = sample();
    // This fixture exercises folder trust and editor completion. Its enclosing
    // checkout already has repository trust in this isolated app-support directory.
    if let Some(found) = tempest_git::discover(&root).filter(|found| found.worktree != root) {
        tempest_project::TrustStore::load(trust.path())
            .trust(found.worktree)
            .unwrap();
    }
    assert!(
        root.join("node_modules/.bin/typescript-language-server")
            .is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let path = root.join("src/completion/view.tsx");
    cx.executor().allow_parking();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        theme_adapter::register_fonts(app);
        app.bind_keys(actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_project(root, cx);
        view.open_document(path, cx);
        view.begin_folder_trust(trust.path().to_owned(), cx);
        window.activate_window();
        view
    });
    let owner = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_for(&mut visual, "folder trust", |_, app| {
        owner.read(app).trust_dialog_visible()
    });
    owner.update(&mut visual, |view, cx| view.answer_folder_trust(true, cx));
    wait_for(
        &mut visual,
        "the loaded TSX document and project server",
        |window, app| {
            owner.update(app, |view, cx| {
                view.language_server_settled()
                    && view.text_length_utf16(window, cx) == Some(VIEW.len())
            })
        },
    );
    let (source, byte) = tsx_attribute_source();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.replace_text_in_range(Some(0..VIEW.len()), &source, window, cx);
            view.select_at(byte, false, false, cx);
        });
    });
    wait_for(
        &mut visual,
        "diagnostics for the incomplete attribute",
        |_, app| !owner.read(app).active_diagnostic_codes().is_empty(),
    );
    visual.simulate_keystrokes("ctrl-space");
    wait_for(
        &mut visual,
        "the resolved title completion",
        |window, app| {
            owner.update(app, |view, cx| {
                view.arrange_completion_scene_ready("completion-tsx", window, cx)
            })
        },
    );

    let state = |visual: &mut VisualTestContext| {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                let editable = view.text_input_editable_range(window, cx).unwrap();
                let text = view
                    .text_for_range(editable, &mut None, window, cx)
                    .unwrap();
                let selection = view.selected_text_range(false, window, cx).unwrap().range;
                (text, selection)
            })
        })
    };
    let expected = VIEW.replace("title=\"Tempest\"", "title=\"\"");
    let first = expected.find("title=\"").unwrap() + "title=\"".len();
    visual.simulate_keystrokes("enter");
    assert_eq!(state(&mut visual), (expected.clone(), first..first));
    visual.simulate_keystrokes("tab");
    assert_eq!(state(&mut visual), (expected.clone(), first + 1..first + 1));
    wait_for(&mut visual, "effective code style", |_, app| {
        owner.read(app).code_style_settled()
    });
    let style = visual.update(|_, app| owner.read(app).code_style_for_page());
    assert!(style.insert_spaces.value);
    assert_eq!(style.indent_size.value, 2, "Prettier's default indent size");
    let indent = " ".repeat(style.indent_size.value as usize);
    let mut indented = expected;
    indented.insert_str(first + 1, &indent);
    visual.simulate_keystrokes("tab");
    assert_eq!(state(&mut visual).0, indented);
    let session = owner
        .update(&mut visual, |view, _| {
            view.take_language_server_for_shutdown()
        })
        .unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(session.shutdown());
}

#[test]
fn tsx_component_completion_adds_its_import() {
    run(async {
        let source = VIEW
            .replace("import { Card } from \"./format.js\";\n\n", "")
            .replace("<Card ", "<Car ");
        let byte = source.find("<Car ").unwrap() + "<Car".len();
        let fixture = Fixture::source("view.tsx", &source).await;
        let doc = accept_tsx_completion(&fixture, byte, "Card").await;
        let accepted = doc.buffer.as_ref().unwrap().serialize();
        assert!(
            doc.snippet.is_none(),
            "a JSX tag name starts no call snippet session"
        );
        assert_eq!(accepted, VIEW.replacen("./format.js", "./format", 1));
        assert_eq!(
            accepted.lines().next(),
            Some("import { Card } from \"./format\";")
        );
        fixture.session.shutdown().await;
    });
}

#[test]
fn tsx_source_has_no_new_error_after_completion() {
    run(async {
        let (source, byte) = tsx_attribute_source();
        let mut fixture = Fixture::source("view.tsx", &source).await;
        let before = fixture.diagnostics().await;
        let doc = accept_tsx_completion(&fixture, byte, "title").await;
        let accepted = doc.buffer.as_ref().unwrap().serialize();
        fixture.change(&accepted).await;
        let after = fixture.diagnostics().await;
        println!("TSX diagnostics before: {before:?}; after: {after:?}");
        let new_errors = after
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity == Some(1)
                    && !before.iter().any(|old| {
                        old.severity == diagnostic.severity
                            && old.code == diagnostic.code
                            && old.message == diagnostic.message
                    })
            })
            .collect::<Vec<_>>();
        assert!(new_errors.is_empty(), "new TSX errors: {new_errors:?}");
        fixture.session.shutdown().await;
    });
}
