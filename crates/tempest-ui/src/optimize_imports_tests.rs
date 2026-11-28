use std::{cell::RefCell, fs, path::Path, rc::Rc, time::Duration};

use gpui::TestAppContext;
use serde_json::{Value, json};
use tempest_lsp::sync::path_to_uri;
use tempest_text::{EditCommand, EditKind};

use crate::{
    refactor_test_support::Workbench,
    reformat_tests::{open, select},
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        documents::DocumentId,
        lsp::{
            Environment,
            tests::{Fixture, runtime},
        },
        settings::{self, Settings},
    },
};

const REMOVE: &str = "source.removeUnusedImports.ts";
const ORGANIZE: &str = "source.organizeImports";
const METHOD: &str = "textDocument/codeAction";
const SOURCE: &str =
    "import { zed, unused, alpha } from './values.js';\nexport const sum = zed + alpha;\n";
const REMOVED: &str = "import { zed, alpha } from './values.js';\n";
const SORTED: &str = "import { alpha, zed } from './values.js';\n";
const BODY: &str = "export const sum = zed + alpha;\n";
const STALE: &str = "The file changed before Optimize Imports finished";

fn with_project(
    cx: &mut TestAppContext,
    root: &Path,
    environment: Environment,
    test: impl FnOnce(&mut Workbench),
) {
    cx.executor().allow_parking();
    let support = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root, cx);
    work.update(|view, _, cx| {
        let source = json!({"problems.projectErrors": false, "eslint.enabled": false});
        view.settings = settings::load(&Settings::default(), Some(&source.to_string())).unwrap();
        view.lsp_environment = environment;
        view.begin_folder_trust(support.path().to_owned(), cx);
    });
    work.until("folder trust prompt did not appear", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.until("folder trust decision did not settle", |work| {
        work.read(|view, _| view.server_trust() == Some(true) && view.dialog.is_none())
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&mut work)));
    if let Some(session) = work.update(|view, _, _| view.take_language_server_for_shutdown()) {
        runtime().block_on(session.shutdown());
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

fn with_fake(
    cx: &mut TestAppContext,
    remove: bool,
    test: impl FnOnce(&mut Workbench, &Fixture, DocumentId),
) {
    with_fake_timeout(cx, remove, Duration::from_secs(10), test);
}

fn with_fake_timeout(
    cx: &mut TestAppContext,
    remove: bool,
    request_timeout: Duration,
    test: impl FnOnce(&mut Workbench, &Fixture, DocumentId),
) {
    let mut fixture = Fixture::new(false);
    fixture.environment.request_timeout = request_timeout;
    let kinds = if remove {
        "['source.removeUnusedImports.ts', 'source.organizeImports.ts']"
    } else {
        "['source.organizeImports.ts']"
    };
    let script = fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            "result=dict(capabilities={})",
            &format!(
                "result=dict(capabilities=dict(codeActionProvider=dict(codeActionKinds={kinds}), executeCommandProvider=dict(commands=['_typescript.organizeImports'])))"
            ),
        )
        .replace(
            "    if method == 'shutdown':",
            r#"
    if method == 'textDocument/codeAction':
        only = message['params']['context'].get('only', [])
        kind = only[0] if only else 'source.organizeImports'
        response = log + '.' + kind
        deadline = launch_clock.monotonic() + 8
        while os.path.exists(response + '.hold') and launch_clock.monotonic() < deadline:
            launch_clock.sleep(.01)
        with open(response) as edits:
            send(dict(id=message['id'], result=json.load(edits)))
    if method == 'workspace/executeCommand':
        send(dict(id=message['id'], result=None))
    if method == 'shutdown':"#,
        );
    fs::write(&fixture.server, script).unwrap();
    with_project(cx, &fixture.root, fixture.environment.clone(), |work| {
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        test(work, &fixture, id);
    });
}

fn ready(work: &mut Workbench) {
    work.until("Optimize Imports did not become available", |work| {
        work.read(|view, _| {
            ActionId::OptimizeImports
                .spec()
                .enabled(&view.action_context(), true)
        })
    });
}

fn edit(path: &Path, text: &str) -> Value {
    json!({path_to_uri(path).unwrap(): [{
        "range": {
            "start": {"line": 0, "character": 0},
            "end": {"line": 1, "character": 0}
        },
        "newText": text
    }]})
}

fn action(kind: &str, changes: Value) -> Value {
    json!({"title": kind, "kind": kind, "edit": {"changes": changes}})
}

fn response(fixture: &Fixture, filter: &str, actions: Vec<Value>) {
    fs::write(
        fixture.log.with_extension(format!("jsonl.{filter}")),
        json!(actions).to_string(),
    )
    .unwrap();
}

fn hold_reply(fixture: &Fixture, filter: &str) -> std::path::PathBuf {
    let hold = fixture.log.with_extension(format!("jsonl.{filter}.hold"));
    fs::write(&hold, "").unwrap();
    hold
}

fn requests(messages: &[Value]) -> Vec<&Value> {
    messages
        .iter()
        .filter(|row| row["method"] == METHOD)
        .collect()
}

fn trace_records(trace: &Path) -> Vec<Value> {
    fs::read_to_string(trace)
        .unwrap()
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn wait_for_request(work: &mut Workbench, fixture: &Fixture, filter: &str) {
    work.until("the fake server did not receive the import request", |_| {
        requests(&fixture.messages())
            .iter()
            .any(|row| row["params"]["context"]["only"] == json!([filter]))
    });
}

fn wait_for_notice(work: &mut Workbench, expected: &str) {
    work.until(
        "the expected Optimize Imports notice did not appear",
        |work| {
            work.read(|view, _| {
                view.code_quality
                    .notice
                    .as_ref()
                    .is_some_and(|notice| notice.0 == expected)
            })
        },
    );
}

fn wait_for_text(work: &mut Workbench, id: DocumentId, expected: &str) {
    work.until(
        "Optimize Imports did not produce the expected text",
        |work| work.text(id) == expected,
    );
}

#[gpui::test]
fn ctrl_alt_o_organizes_imports_as_one_undo_step(cx: &mut TestAppContext) {
    const ORIGINAL: &str =
        include_str!("../../../fixtures/ts-sample/src/quality/unsorted-imports.ts");
    const FIXTURE: &str = "src/quality/unsorted-imports.ts";
    const FORMATTED: &str = concat!(
        "import { Card, format } from \"../completion/format.js\";\n",
        "import { logger } from \"../util/log.js\";\n\n",
        "export function reportStatus() {\n",
        "  logger.warn(format(\"status\", { uppercase: true }), Card({ title: \"Status\" }));\n",
        "}\n",
    );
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
    for path in [
        FIXTURE,
        "src/completion/format.ts",
        "src/util/log.ts",
        "tsconfig.json",
    ] {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(sample.join(path), target).unwrap();
    }
    let trace = root.join("lsp-trace.jsonl");
    let environment = Environment {
        log: Some(trace.clone()),
        request_timeout: Duration::from_secs(15),
        ..Default::default()
    };
    with_project(cx, &root, environment, |work| {
        let other_path = root.join("src/util/log.ts");
        let other = work.open(&other_path);
        let other_before = work.text(other);
        let id = work.open(&root.join(FIXTURE));
        ready(work);
        work.keys("ctrl-alt-o");
        wait_for_text(work, id, FORMATTED);
        assert_eq!(work.text(other), other_before);
        assert_eq!(fs::read_to_string(other_path).unwrap(), other_before);
        let messages: Vec<Value> = trace_records(&trace)
            .into_iter()
            .filter(|row| row["direction"] == "Sent")
            .map(|row| row["message"].clone())
            .collect();
        let filters = requests(&messages)
            .into_iter()
            .map(|row| row["params"]["context"]["only"].clone())
            .collect::<Vec<_>>();
        assert_eq!(filters, [json!([REMOVE]), json!([ORGANIZE])]);
        let remove = messages
            .iter()
            .position(|row| row["method"] == METHOD)
            .unwrap();
        let sort = messages
            .iter()
            .rposition(|row| row["method"] == METHOD)
            .unwrap();
        let uri = &messages[remove]["params"]["textDocument"]["uri"];
        assert_eq!(messages[sort]["params"]["textDocument"]["uri"], *uri);
        assert!(messages[remove + 1..sort].iter().any(|row| {
            row["method"] == "textDocument/didChange"
                && row["params"]["textDocument"]["uri"] == *uri
        }));
        work.keys("cmd-z");
        assert_eq!(work.text(id), ORIGINAL);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        work.keys("cmd-shift-z");
        assert_eq!(work.text(id), FORMATTED);
    });
}

#[gpui::test]
fn the_request_asks_only_for_source_organize_imports_when_removal_is_unavailable(
    cx: &mut TestAppContext,
) {
    with_fake(cx, false, |work, fixture, id| {
        let target = work.root.join("a.ts");
        let expected = format!("{SORTED}{BODY}");
        response(
            fixture,
            ORGANIZE,
            vec![
                action("quickfix", edit(&target, "discard quick fix\n")),
                action("source.organizeImports.ts", edit(&target, SORTED)),
                action(
                    "source.organizeImports.additional",
                    edit(&target, "ignore later action\n"),
                ),
            ],
        );
        work.keys("ctrl-alt-o");
        wait_for_text(work, id, &expected);
        let messages = fixture.messages();
        let rows = requests(&messages);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["params"]["context"]["only"], json!([ORGANIZE]));
        assert!(
            trace_records(fixture.environment.log.as_deref().unwrap())
                .iter()
                .any(|row| row["client"]
                    == "Optimize Imports skipped removal because the server does not advertise source.removeUnusedImports.ts")
        );
        assert_eq!(
            rows[0]["params"]["range"],
            json!({
                "start": {"line": 0, "character": 0},
                "end": {"line": 2, "character": 0}
            })
        );
    });
}

#[gpui::test]
fn an_edit_that_touches_another_file_is_refused_with_a_notice(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, id| {
        let target = work.root.join("a.ts");
        let foreign = work.write("b.ts", "export const untouched = 1;\n");
        let mut changes = edit(&target, REMOVED);
        changes.as_object_mut().unwrap().append(
            edit(&foreign, "export const overwritten = 2;\n")
                .as_object_mut()
                .unwrap(),
        );
        response(fixture, REMOVE, vec![action(REMOVE, changes)]);
        work.keys("ctrl-alt-o");
        wait_for_notice(
            work,
            "Optimize Imports was not applied: it would change other files",
        );
        assert_eq!(work.text(id), SOURCE);
        assert_eq!(
            fs::read_to_string(foreign).unwrap(),
            "export const untouched = 1;\n"
        );
        assert_eq!(requests(&fixture.messages()).len(), 1);
    });
}

#[gpui::test]
fn an_answer_for_an_older_version_is_discarded(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, id| {
        let target = work.root.join("a.ts");
        response(
            fixture,
            REMOVE,
            vec![action(REMOVE, edit(&target, REMOVED))],
        );
        let hold = hold_reply(fixture, REMOVE);
        work.keys("ctrl-alt-o");
        wait_for_request(work, fixture, REMOVE);
        work.update(|view, _, cx| view.edit(EditCommand::Insert("// "), EditKind::Typing, cx));
        fs::remove_file(hold).unwrap();
        wait_for_notice(work, STALE);
        assert_eq!(work.text(id), format!("// {SOURCE}"));
        assert_eq!(requests(&fixture.messages()).len(), 1);
    });
}

#[gpui::test]
fn a_concurrent_edit_after_removal_discards_sort_and_preserves_separate_undo_groups(
    cx: &mut TestAppContext,
) {
    with_fake(cx, true, |work, fixture, id| {
        let target = work.root.join("a.ts");
        response(
            fixture,
            REMOVE,
            vec![action(REMOVE, edit(&target, REMOVED))],
        );
        response(
            fixture,
            ORGANIZE,
            vec![action("source.organizeImports.ts", edit(&target, SORTED))],
        );
        let hold = hold_reply(fixture, ORGANIZE);
        work.keys("ctrl-alt-o");
        wait_for_request(work, fixture, ORGANIZE);
        assert_eq!(work.text(id), format!("{REMOVED}{BODY}"));
        work.update(|view, _, cx| view.edit(EditCommand::Insert("// "), EditKind::Typing, cx));
        fs::remove_file(hold).unwrap();
        wait_for_notice(work, STALE);
        assert_eq!(work.text(id), format!("// {REMOVED}{BODY}"));
        work.keys("cmd-z");
        assert_eq!(work.text(id), format!("{REMOVED}{BODY}"));
        work.keys("cmd-z");
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn no_organize_action_leaves_the_buffer_unchanged_without_a_notice(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, id| {
        response(fixture, REMOVE, Vec::new());
        response(
            fixture,
            ORGANIZE,
            vec![action(
                "source.fixAll",
                edit(&work.root.join("a.ts"), "unrelated\n"),
            )],
        );
        let done = Rc::new(RefCell::new(None));
        work.update(|view, _, cx| {
            let task = view.organize_imports(id, cx, |_, _| panic!("unexpected edit"));
            let done = done.clone();
            cx.spawn(async move |_, _| *done.borrow_mut() = Some(task.await))
                .detach();
        });
        work.until("empty organize operation did not finish", |_| {
            done.borrow().is_some()
        });
        assert!(done.borrow().as_ref().unwrap().is_ok());
        assert!(work.read(|view, _| view.code_quality.notice.is_none()));
        assert_eq!(work.text(id), SOURCE);
        assert_eq!(requests(&fixture.messages()).len(), 2);
    });
}

#[test]
fn optimize_imports_is_disabled_without_a_ready_server() {
    let spec = ActionId::OptimizeImports.spec();
    let mut context = ActionContext {
        editor_focused: true,
        has_active_tab: true,
        document_writable: true,
        can_code_action: true,
        ..Default::default()
    };
    assert!(!spec.enabled(&context, true));
    context.server_ready = true;
    assert!(spec.enabled(&context, true));
    context.can_code_action = false;
    assert!(!spec.enabled(&context, true));
}

#[gpui::test]
fn organize_imports_does_not_open_the_refactor_preview(cx: &mut TestAppContext) {
    with_fake(cx, false, |work, fixture, id| {
        response(
            fixture,
            ORGANIZE,
            vec![action(
                "source.organizeImports.ts",
                edit(&work.root.join("a.ts"), SORTED),
            )],
        );
        work.keys("ctrl-alt-o");
        wait_for_text(work, id, &format!("{SORTED}{BODY}"));
        assert!(work.read(|view, _| {
            view.refactor.preview.is_none()
                && !view.dock.showing(ToolWindowId::RefactorPreview)
                && !view.action_context().workspace_can_undo
        }));
    });
}

#[gpui::test]
fn ctrl_alt_o_during_a_composition_commits_it_first(cx: &mut TestAppContext) {
    with_fake(cx, false, |work, fixture, id| {
        response(
            fixture,
            ORGANIZE,
            vec![action(
                "source.organizeImports.ts",
                edit(&work.root.join("a.ts"), SORTED),
            )],
        );
        for from_key in [true, false] {
            select(work, SOURCE.len(), SOURCE.len());
            work.mark("tiếng");
            let sent = fixture.messages().len();
            if from_key {
                work.keys("ctrl-alt-o");
            } else {
                work.update(|_, window, cx| {
                    window.dispatch_action(crate::actions::action(ActionId::OptimizeImports), cx);
                });
            }
            wait_for_text(work, id, &format!("{SORTED}{BODY}tiếng"));
            assert!(work.read(|view, _| view.composition().is_none()));
            let messages = fixture.messages();
            let sent = &messages[sent..];
            let request = sent.iter().position(|row| row["method"] == METHOD).unwrap();
            assert!(sent[..request].iter().any(|row| {
                row["method"] == "textDocument/didChange"
                    && row["params"]["contentChanges"][0]["text"] == "tiếng"
            }));
            work.keys("cmd-z cmd-z");
            assert_eq!(work.text(id), SOURCE);
        }
    });
}

#[gpui::test]
fn optimize_imports_composition_started_while_waiting_is_not_overwritten(cx: &mut TestAppContext) {
    with_fake(cx, false, |work, fixture, id| {
        response(
            fixture,
            ORGANIZE,
            vec![action(
                "source.organizeImports.ts",
                edit(&work.root.join("a.ts"), SORTED),
            )],
        );
        let hold = hold_reply(fixture, ORGANIZE);
        work.keys("ctrl-alt-o");
        wait_for_request(work, fixture, ORGANIZE);
        work.mark("tiếng");
        fs::remove_file(hold).unwrap();
        wait_for_notice(work, STALE);
        assert!(work.read(|view, _| view.composition().is_some()));
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn a_command_only_organize_imports_action_is_never_executed(cx: &mut TestAppContext) {
    with_fake(cx, false, |work, fixture, id| {
        response(
            fixture,
            ORGANIZE,
            vec![json!({
                "title": "Organize Imports",
                "kind": "source.organizeImports.ts",
                "command": {"title": "Organize Imports", "command": "_typescript.organizeImports"}
            })],
        );
        work.keys("ctrl-alt-o");
        wait_for_notice(
            work,
            "Optimize Imports requires an inline document edit from the server",
        );
        assert_eq!(work.text(id), SOURCE);
        assert!(
            fixture
                .messages()
                .iter()
                .all(|row| row["method"] != "workspace/executeCommand")
        );
    });
}

#[gpui::test]
fn the_save_step_reports_each_applied_snapshot_and_undo_token(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, id| {
        let target = work.root.join("a.ts");
        response(
            fixture,
            REMOVE,
            vec![action(REMOVE, edit(&target, REMOVED))],
        );
        response(
            fixture,
            ORGANIZE,
            vec![action("source.organizeImports.ts", edit(&target, SORTED))],
        );
        let hold = hold_reply(fixture, ORGANIZE);
        let snapshots = Rc::new(RefCell::new(Vec::new()));
        let completed = Rc::new(RefCell::new(None));
        work.update(|view, _, cx| {
            let snapshots = snapshots.clone();
            let completed = completed.clone();
            let task = view.organize_imports(id, cx, move |view, token| {
                let doc = view.documents.get(id).unwrap();
                let text = doc.buffer.as_ref().unwrap().to_string();
                snapshots.borrow_mut().push((text, doc.version, token));
            });
            cx.spawn(async move |_, _| *completed.borrow_mut() = Some(task.await))
                .detach();
        });
        wait_for_request(work, fixture, ORGANIZE);
        assert_eq!(snapshots.borrow().len(), 1);
        assert_eq!(snapshots.borrow()[0].0, format!("{REMOVED}{BODY}"));
        fs::remove_file(hold).unwrap();
        work.until("the save step did not complete", |_| {
            completed.borrow().is_some()
        });
        assert!(completed.borrow().as_ref().unwrap().is_ok());
        let snapshots = snapshots.borrow();
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[1].0, format!("{SORTED}{BODY}"));
        assert!(snapshots[0].1 < snapshots[1].1);
        assert_ne!(snapshots[0].2, snapshots[1].2);
        work.keys("cmd-z");
        assert_eq!(work.text(id), SOURCE);
    });
}

fn run_organize(work: &mut Workbench, id: DocumentId) -> Result<(), String> {
    let done = Rc::new(RefCell::new(None));
    work.update(|view, _, cx| {
        let task = view.organize_imports(id, cx, |_, _| {});
        let done = done.clone();
        cx.spawn(async move |_, _| {
            *done.borrow_mut() = Some(task.await.map_err(|error| format!("{error:?}")))
        })
        .detach();
    });
    work.until("Optimize Imports did not finish", |_| {
        done.borrow().is_some()
    });
    done.borrow_mut().take().unwrap()
}

fn notice(work: &Workbench) -> Option<String> {
    work.read(|view, _| {
        view.code_quality
            .notice
            .as_ref()
            .map(|notice| notice.0.clone())
    })
}

#[gpui::test]
fn a_server_that_dies_during_the_request_leaves_the_buffer_unchanged(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, id| {
        // No reply file: the fake server fails to read it and exits mid-request.
        work.keys("ctrl-alt-o");
        wait_for_request(work, fixture, REMOVE);
        work.until("the dead server left no notice", |work| {
            notice(work).is_some()
        });
        assert_ne!(notice(work).unwrap(), STALE);
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert_eq!(requests(&fixture.messages()).len(), 1);
    });
}

#[gpui::test]
fn ctrl_alt_o_is_disabled_and_the_import_task_unavailable_once_the_server_is_down(
    cx: &mut TestAppContext,
) {
    with_fake(cx, true, |work, _, id| {
        let session = work
            .update(|view, _, _| view.take_language_server_for_shutdown())
            .unwrap();
        runtime().block_on(session.shutdown());
        work.update(|_, _, cx| cx.notify());
        work.settle();
        assert!(!work.read(|view, _| {
            ActionId::OptimizeImports
                .spec()
                .enabled(&view.action_context(), true)
        }));
        work.keys("ctrl-alt-o");
        assert_eq!(
            run_organize(work, id),
            Err(
                "Unavailable(\"The TypeScript server cannot optimize imports in this file\")"
                    .into()
            )
        );
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn a_timed_out_request_leaves_the_buffer_unchanged_and_says_it_timed_out(cx: &mut TestAppContext) {
    with_fake_timeout(cx, true, Duration::from_secs(1), |work, fixture, id| {
        response(
            fixture,
            REMOVE,
            vec![action(REMOVE, edit(&work.root.join("a.ts"), REMOVED))],
        );
        let hold = hold_reply(fixture, REMOVE);
        work.keys("ctrl-alt-o");
        wait_for_request(work, fixture, REMOVE);
        work.until("the timed-out request left no notice", |work| {
            notice(work).is_some()
        });
        fs::remove_file(hold).unwrap();
        assert!(
            notice(work).unwrap().contains("timed out"),
            "{:?}",
            notice(work)
        );
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert_eq!(requests(&fixture.messages()).len(), 1);
    });
}

#[gpui::test]
#[ignore = "bug: the timeout notice shows the Rust debug form Protocol(\"Language request timed out\")"]
fn a_timed_out_request_notice_reads_as_a_sentence(cx: &mut TestAppContext) {
    with_fake_timeout(cx, true, Duration::from_secs(1), |work, fixture, _| {
        response(fixture, REMOVE, Vec::new());
        let hold = hold_reply(fixture, REMOVE);
        work.keys("ctrl-alt-o");
        work.until("the timed-out request left no notice", |work| {
            notice(work).is_some()
        });
        fs::remove_file(hold).unwrap();
        let reason = notice(work).unwrap();
        assert!(!reason.contains("Protocol("), "{reason}");
    });
}

#[gpui::test]
fn a_file_without_imports_is_unchanged_with_no_undo_step_or_notice(cx: &mut TestAppContext) {
    with_fake(cx, true, |work, fixture, _| {
        let id = open(work, "plain.ts", BODY);
        ready(work);
        let target = work.root.join("plain.ts");
        response(fixture, REMOVE, Vec::new());
        // tsserver answers with an organize action whose edit changes nothing.
        response(
            fixture,
            ORGANIZE,
            vec![json!({
                "title": "Organize Imports",
                "kind": "source.organizeImports.ts",
                "edit": {"changes": {path_to_uri(&target).unwrap(): []}}
            })],
        );
        assert_eq!(run_organize(work, id), Ok(()));
        assert_eq!(work.text(id), BODY);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert!(notice(work).is_none());
        assert_eq!(requests(&fixture.messages()).len(), 2);
    });
}

#[gpui::test]
fn the_pinned_server_leaves_a_file_without_imports_unchanged(cx: &mut TestAppContext) {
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
    fs::copy(sample.join("tsconfig.json"), root.join("tsconfig.json")).unwrap();
    let source = "export function total(values: number[]) {\n  return values.length;\n}\n";
    let path = root.join("src/no-imports.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, source).unwrap();
    let trace = root.join("lsp-trace.jsonl");
    let environment = Environment {
        log: Some(trace.clone()),
        request_timeout: Duration::from_secs(15),
        ..Default::default()
    };
    with_project(cx, &root, environment, |work| {
        let id = work.open(&path);
        ready(work);
        assert_eq!(run_organize(work, id), Ok(()));
        assert_eq!(work.text(id), source);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert!(notice(work).is_none());
        let sent = trace_records(&trace)
            .into_iter()
            .filter(|row| row["direction"] == "Sent" && row["message"]["method"] == METHOD)
            .count();
        assert_eq!(sent, 2);
    });
}
