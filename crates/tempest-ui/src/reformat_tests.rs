use std::{fs, ops::Range, path::Path, time::Duration};

use gpui::TestAppContext;
use serde_json::{Value, json};
use tempest_text::{EditCommand, EditKind, Selection, SelectionSet};

use crate::{
    foundation::Foundation,
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        documents::{Document, DocumentId},
        lsp::{
            Environment,
            tests::{Fixture, runtime},
        },
        settings::{self, Settings},
    },
};

const WHOLE: &str = "textDocument/formatting";
const RANGE: &str = "textDocument/rangeFormatting";
const SOURCE: &str = "let x=1;\nlet keep = 2;\nlet y=3;   ";
const FORMATTED: &str = "let x = 1;\nlet keep = 2;\nlet y = 3;   ";
const CLEAN: &str = "let x = 1;\nlet keep = 2;\nlet y = 3;\n";
const CONFIG: &str = "[*]\nindent_style=tab\nindent_size=2\ntab_width=8\ntrim_trailing_whitespace=true\ninsert_final_newline=true\n";

fn with_project(
    cx: &mut TestAppContext,
    root: &Path,
    environment: Environment,
    trust: bool,
    prettier: bool,
    suite: impl FnOnce(&mut Workbench),
) {
    cx.executor().allow_parking();
    let support = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root, cx);
    work.update(|view, _, cx| {
        let source = json!({
            "prettier.enabled": prettier,
            "problems.projectErrors": false,
            "eslint.enabled": false
        });
        view.settings = settings::load(&Settings::default(), Some(&source.to_string())).unwrap();
        view.lsp_environment = environment;
        view.begin_folder_trust(support.path().to_owned(), cx);
    });
    work.until("folder trust prompt did not appear", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(trust, cx));
    work.until("folder trust answer did not settle", |work| {
        work.read(|view, _| view.server_trust() == Some(trust) && view.dialog.is_none())
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| suite(&mut work)));
    if let Some(session) = work.update(|view, _, _| view.take_language_server_for_shutdown()) {
        runtime().block_on(session.shutdown());
    }
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
}

fn with_fake(
    cx: &mut TestAppContext,
    range_provider: bool,
    suite: impl FnOnce(&mut Workbench, &Fixture),
) {
    with_fake_formatters(cx, range_provider, false, suite);
}

pub(crate) fn with_fake_formatters(
    cx: &mut TestAppContext,
    range_provider: bool,
    prettier: bool,
    suite: impl FnOnce(&mut Workbench, &Fixture),
) {
    let fixture = Fixture::new(false);
    let range = if range_provider { "True" } else { "False" };
    let script = fs::read_to_string(&fixture.server).unwrap()
        .replace("result=dict(capabilities={})", &format!("result=dict(capabilities=dict(documentFormattingProvider=True, documentRangeFormattingProvider={range}))"))
        .replace("    if method == 'shutdown':", r#"
    if method in ('textDocument/formatting', 'textDocument/rangeFormatting'):
        deadline = launch_clock.monotonic() + 4
        while os.path.exists(log + '.hold') and launch_clock.monotonic() < deadline:
            launch_clock.sleep(.01)
        with open(log + '.edits') as edits:
            send(dict(id=message['id'], result=json.load(edits)))
    if method == 'shutdown':"#);
    fs::write(&fixture.server, script).unwrap();
    with_project(
        cx,
        &fixture.root,
        fixture.environment.clone(),
        true,
        prettier,
        |work| suite(work, &fixture),
    );
}

pub(crate) fn open(work: &mut Workbench, name: &str, source: &str) -> DocumentId {
    let path = work.write(name, source);
    work.open(&path)
}

pub(crate) fn ready(work: &mut Workbench) {
    work.until(
        "the TypeScript formatter did not become available",
        |work| work.read(|view, _| view.action_context().server_ready),
    );
}

pub(crate) fn requests(fixture: &Fixture) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(is_formatting)
        .collect()
}

fn is_formatting(message: &Value) -> bool {
    matches!(message["method"].as_str(), Some(WHOLE | RANGE))
}

pub(crate) fn response(fixture: &Fixture, edits: Vec<Value>) {
    fs::write(
        fixture.log.with_extension("jsonl.edits"),
        json!(edits).to_string(),
    )
    .unwrap();
}

fn edit(line: usize, range: Range<usize>, text: &str) -> Value {
    json!({
        "range": {
            "start": {"line":line,"character":range.start},
            "end": {"line":line,"character":range.end}
        },
        "newText": text
    })
}

fn active_document_mut(view: &mut Foundation) -> &mut Document {
    let id = view.documents.active.unwrap();
    view.documents.get_mut(id).unwrap()
}

pub(crate) fn select(work: &mut Workbench, anchor: usize, head: usize) {
    work.update(|view, _, cx| {
        active_document_mut(view).selections = SelectionSet {
            selections: vec![Selection { anchor, head }],
        };
        cx.notify();
    });
    work.settle();
}

pub(crate) fn wait_for_text(work: &mut Workbench, id: DocumentId, expected: &str) {
    work.until("formatting did not produce the expected text", |work| {
        work.text(id) == expected
    });
}

fn assignments() -> Vec<Value> {
    vec![edit(0, 5..6, " = "), edit(2, 5..6, " = ")]
}

#[gpui::test]
fn alt_cmd_l_formats_the_whole_file_as_one_undo_step(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        response(fixture, assignments());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, FORMATTED);
        let requests = requests(fixture);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["method"], WHOLE);
        work.keys("cmd-z");
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.active().unwrap().history.can_undo()));
    });
}

#[gpui::test]
fn alt_cmd_l_with_a_selection_sends_range_formatting_only(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", "let x='🦀'; let y=3;");
        ready(work);
        select(work, 14, 22);
        response(fixture, vec![edit(0, 17..18, " = ")]);
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let x='🦀'; let y = 3;");
        let requests = requests(fixture);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["method"], RANGE);
        assert_eq!(requests[0]["params"]["range"], edit(0, 12..20, "")["range"]);
        work.keys("cmd-z");
        assert_eq!(work.text(id), "let x='🦀'; let y=3;");
    });
}

#[gpui::test]
fn options_follow_editorconfig_over_app_defaults(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        work.write(".editorconfig", CONFIG);
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        response(fixture, assignments());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, CLEAN);
        assert_eq!(
            requests(fixture)[0]["params"]["options"],
            json!({
                "tabSize":8, "indentSize":2, "insertSpaces":false, "trimTrailingWhitespace":true,
                "insertFinalNewline":true, "trimFinalNewlines":false
            })
        );
    });
}

#[gpui::test]
fn whole_file_reformat_includes_the_editorconfig_cleanup_in_the_same_undo_step(
    cx: &mut TestAppContext,
) {
    with_fake(cx, true, |work, fixture| {
        work.write(".editorconfig", CONFIG);
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        response(fixture, assignments());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, CLEAN);
        work.keys("cmd-z");
        assert_eq!(work.text(id), SOURCE);
        work.keys("cmd-shift-z");
        assert_eq!(work.text(id), CLEAN);
    });
}

#[gpui::test]
fn selection_reformat_skips_whole_file_cleanup(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        work.write(".editorconfig", CONFIG);
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        select(work, 0, 8);
        response(fixture, vec![edit(0, 5..6, " = ")]);
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let x = 1;\nlet keep = 2;\nlet y=3;   ");
    });
}

#[gpui::test]
fn range_edits_outside_the_selection_are_dropped(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        select(work, 4, 7);
        response(
            fixture,
            vec![
                edit(0, 3..5, "bad"),
                edit(0, 5..6, " = "),
                edit(2, 5..6, " = "),
            ],
        );
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let x = 1;\nlet keep = 2;\nlet y=3;   ");
    });
}

#[gpui::test]
fn selection_without_a_range_provider_uses_the_quality_notice(cx: &mut TestAppContext) {
    with_fake(cx, false, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        select(work, 0, 8);
        work.keys("alt-cmd-l");
        work.until(
            "the formatter did not report its missing range capability",
            |work| {
                work.read(|view, _| {
                    view.code_quality.notice.as_ref().is_some_and(|notice| {
                        notice.0 == "The TypeScript server cannot format a selection"
                    })
                })
            },
        );
        assert_eq!(work.text(id), SOURCE);
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn a_formatting_answer_for_an_older_version_is_discarded(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        response(fixture, assignments());
        let hold = fixture.log.with_extension("jsonl.hold");
        fs::write(&hold, "").unwrap();
        work.keys("alt-cmd-l");
        work.until("no pending formatter request", |_| {
            requests(fixture).len() == 1
        });
        work.update(|view, _, cx| view.edit(EditCommand::Insert("// "), EditKind::Isolated, cx));
        fs::remove_file(hold).unwrap();
        wait_for_rejected_edit(work);
        assert_eq!(work.text(id), format!("// {SOURCE}"));
    });
}

#[gpui::test]
fn a_composition_started_while_waiting_is_not_overwritten(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        response(fixture, assignments());
        let hold = fixture.log.with_extension("jsonl.hold");
        fs::write(&hold, "").unwrap();
        work.keys("alt-cmd-l");
        work.until("no pending formatter request", |_| {
            requests(fixture).len() == 1
        });
        work.mark("tiếng");
        fs::remove_file(hold).unwrap();
        wait_for_rejected_edit(work);
        assert!(work.read(|view, _| view.composition().is_some()));
        assert_eq!(work.text(id), SOURCE);
    });
}

pub(crate) fn wait_for_rejected_edit(work: &mut Workbench) {
    work.until("the stale edit was not rejected", |work| {
        work.read(|view, _| {
            view.code_quality
                .notice
                .as_ref()
                .is_some_and(|notice| notice.0 == "The file changed before Reformat Code finished")
        })
    });
}

#[gpui::test]
fn the_caret_stays_on_its_line_after_reformat(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", "let x=1;\nlet y=2222;\n");
        ready(work);
        select(work, 19, 19);
        response(fixture, vec![edit(1, 5..10, "")]);
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let x=1;\nlet y;\n");
        assert_eq!(
            work.read(|view, _| view.caret_position()),
            Some("2:7".into())
        );
        work.keys("cmd-z");
        assert_eq!(
            work.read(|view, _| view.caret_position()),
            Some("2:11".into())
        );
    });
}

#[gpui::test]
fn reformat_is_disabled_for_read_only_and_non_js_ts_documents(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        open(work, "a.ts", SOURCE);
        ready(work);
        work.update(|view, _, cx| {
            active_document_mut(view).read_only_reason = Some("Read only".into());
            cx.notify();
        });
        assert!(!work.read(|view, _| {
            ActionId::ReformatCode
                .spec()
                .enabled(&view.action_context(), true)
        }));
        work.keys("alt-cmd-l");
        open(work, "sample.json", "{}");
        assert!(!work.read(|view, _| {
            ActionId::ReformatCode
                .spec()
                .enabled(&view.action_context(), true)
        }));
        work.keys("alt-cmd-l");
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn alt_cmd_l_in_the_find_field_still_toggles_find_in_selection(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        select(work, 0, 8);
        work.keys("cmd-f");
        assert!(work.read(|view, _| view.find_focused()));
        work.keys("alt-cmd-l");
        assert!(work.read(|view, _| view.action_context().find_scoped));
        assert_eq!(
            work.read(|view, _| view.documents.active().unwrap().find.scope.clone()),
            vec![0..8]
        );
        work.keys("alt-cmd-l");
        assert!(!work.read(|view, _| view.action_context().find_scoped));
        assert!(requests(fixture).is_empty());
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn alt_cmd_l_during_a_composition_commits_it_first(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", "let x=1;");
        ready(work);
        response(fixture, vec![edit(0, 10..11, " = ")]);
        for use_shortcut in [true, false] {
            select(work, 5, 5);
            work.mark("tiếng");
            assert!(work.read(|view, _| view.composition().is_some()));
            let received = fixture.messages().len();
            if use_shortcut {
                work.keys("alt-cmd-l");
            } else {
                // A menu dispatch also needs to commit the mark before requesting edits.
                work.update(|_, window, cx| {
                    window.dispatch_action(crate::actions::action(ActionId::ReformatCode), cx);
                });
            }
            wait_for_text(work, id, "let xtiếng = 1;");
            assert!(!work.read(|view, _| view.composition().is_some()));
            let messages = fixture.messages();
            let sent = &messages[received..];
            let request = sent.iter().position(is_formatting).unwrap();
            assert!(sent[..request].iter().any(|message| {
                message["method"] == "textDocument/didChange"
                    && message["params"]["contentChanges"][0]["text"] == "tiếng"
            }));
            work.keys("cmd-z cmd-z");
            assert_eq!(work.text(id), "let x=1;");
        }
    });
}

#[gpui::test]
fn typing_then_alt_cmd_l_in_the_same_frame_formats_the_new_text(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", "let x=1;");
        ready(work);
        select(work, 5, 5);
        response(fixture, vec![edit(0, 6..7, " = ")]);
        work.update(|view, window, cx| {
            view.edit(EditCommand::Insert("y"), EditKind::Typing, cx);
            assert!(
                view.documents
                    .get(id)
                    .unwrap()
                    .lsp_edits
                    .as_ref()
                    .is_some_and(|edits| !edits.is_empty())
            );
            window.dispatch_action(crate::actions::action(ActionId::ReformatCode), cx);
        });
        wait_for_text(work, id, "let xy = 1;");
        let messages = fixture.messages();
        let request = messages.iter().position(is_formatting).unwrap();
        assert!(messages[..request].iter().any(|message| {
            message["method"] == "textDocument/didChange"
                && message["params"]["contentChanges"][0]["text"] == "y"
        }));
    });
}

#[gpui::test]
fn reformat_keeps_breakpoints_on_unchanged_lines(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        work.update(|view, _, _| active_document_mut(view).breakpoints.toggle(1));
        response(fixture, assignments());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, FORMATTED);
        assert_eq!(
            work.read(|view, _| view.documents.active().unwrap().breakpoints.enabled_lines()),
            [2]
        );
    });
}

pub(crate) fn with_pinned_server(
    cx: &mut TestAppContext,
    prettier: bool,
    suite: impl FnOnce(&mut Workbench, &Path),
) {
    let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    let bin = sample.join("node_modules/.bin");
    assert!(
        bin.join("typescript-language-server").is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    fs::copy(sample.join("package.json"), root.join("package.json")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"typeAcquisition":{"enable":false}}"#,
    )
    .unwrap();
    let trace = root.join("trace.jsonl");
    let mut environment = Environment {
        log: Some(trace.clone()),
        request_timeout: Duration::from_secs(15),
        ..Default::default()
    };
    environment.path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&environment.path)))
            .unwrap();
    with_project(cx, &root, environment, false, prettier, |work| {
        suite(work, &trace)
    });
}

pub(crate) fn formatting_methods(trace: &Path) -> Vec<String> {
    fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|frame| frame["direction"] == "Sent" && is_formatting(&frame["message"]))
        .map(|frame| frame["message"]["method"].as_str().unwrap().to_owned())
        .collect()
}

#[gpui::test]
fn ts_sample_formatting_tests_disable_prettier_and_assert_the_server_request(
    cx: &mut TestAppContext,
) {
    with_pinned_server(cx, false, |work, trace| {
        let id = open(work, "a.ts", SOURCE.trim_end());
        ready(work);
        assert!(work.read(|view, _| {
            ActionId::ReformatCode
                .spec()
                .enabled(&view.action_context(), true)
        }));
        work.keys("alt-cmd-l");
        wait_for_text(work, id, FORMATTED.trim_end());
        select(work, 0, "let x = 1;".len());
        work.update(|view, _, cx| {
            view.edit(EditCommand::Insert("let x=1;"), EditKind::Isolated, cx)
        });
        select(work, 0, 8);
        work.keys("alt-cmd-l");
        wait_for_text(work, id, FORMATTED.trim_end());

        assert_eq!(formatting_methods(trace), [WHOLE, RANGE]);
    });
}
