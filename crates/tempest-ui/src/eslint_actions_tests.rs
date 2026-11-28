use super::*;
use crate::{
    intentions::PreviewState,
    refactor_popup::Mode,
    refactor_test_support::{Workbench, edit_file, with_server},
    state::{
        documents::DocumentId,
        intentions::{Row, Section},
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::TestAppContext;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tempest_format::TextEdit;
use tempest_text::{Change, EditKind, Transaction};

const SOURCE: &str = "\u{feff}let first = 1;\r\nlet second = 2;\r\n";
const FIRST_FIXED: &str = "\u{feff}const first = 1;\r\nlet second = 2;\r\n";
const ALL_FIXED: &str = "\u{feff}const first = 1;\r\nconst second = 2;\r\n";
const FIRST_FIX: &str = "Fix prefer-const: Use const for first.";
const SUGGESTION: &str = "Rename first to initial";
const SERVER_TITLE: &str = "Server rewrite";
const SERVER_SCRIPT: &str = r#"
    if method == 'textDocument/codeAction':
        with open(log + '.actions') as source:
            send(dict(id=message['id'], result=json.load(source)))
"#;
const TOOL_SCRIPT: &str = r#"#!/bin/sh
case " $* " in
  *" --fix-dry-run "*)
    /bin/cat > fix-input
    /bin/cat eslint-fix.json
    ;;
  *)
    /bin/cat > lint-input
    printf '%s\n' "$$" >> eslint-lint-pids
    while [ -f eslint-wait ]; do /bin/sleep 0.02; done
    /bin/cat eslint-lint.json
    ;;
esac
"#;
const WORKER_SCRIPT: &str = r#"
import json, os, sys, time
from pathlib import Path

with open("eslint-worker-pids", "a") as pids:
    print(os.getpid(), file=pids)
for line in sys.stdin:
    request = json.loads(line)
    op = request["op"]
    with open(f"{op}-pids", "a") as pids:
        print(os.getpid(), file=pids)
    Path(f"{op}-input").write_bytes(request["text"].encode())
    if op == "lint" and Path(request["file"]).name == "blocked.ts":
        Path("lint-blocked").touch()
        while Path("hold-live-lint").exists():
            time.sleep(0.02)
    if op == "actions":
        while Path("eslint-wait").exists():
            time.sleep(0.02)
        if Path("eslint-action-error").exists():
            print(json.dumps({
                "id": request["id"], "ready": True,
                "report": {"ignored": False, "diagnostics": []},
            }), flush=True)
            continue
    result = json.loads(Path("eslint-fix.json" if op == "fix" else "eslint-lint.json").read_text())[0]
    diagnostics = [{
        "start": {"line": m["line"] - 1, "column": m["column"] - 1},
        "end": {"line": m["endLine"] - 1, "column": m["endColumn"] - 1},
        "severity": "error", "message": m["message"], "rule": m["ruleId"], "fatal": False,
    } for m in result["messages"]]
    print(json.dumps({
        "id": request["id"], "ready": True,
        "report": {"ignored": False, "diagnostics": diagnostics},
        "messages": result["messages"], "output": result.get("output"),
    }), flush=True)
"#;

fn declare_tool(work: &Workbench) {
    work.write(
        "package.json",
        r#"{"devDependencies":{"eslint":"10.14.0"}}"#,
    );
}

fn install_tool(work: &mut Workbench) {
    declare_tool(work);
    fs::create_dir_all(work.root.join("node_modules/.bin")).unwrap();
    let bin = work.write("node_modules/.bin/eslint", TOOL_SCRIPT);
    fs::set_permissions(bin, fs::Permissions::from_mode(0o755)).unwrap();
    work.write(
        "eslint-lint.json",
        json!([{"messages": [{
            "ruleId": "prefer-const", "severity": 2, "message": "Use const for first.",
            "line": 1, "column": 5, "endLine": 1, "endColumn": 10,
            "fix": {"range": [0, 3], "text": "const"},
            "suggestions": [{"desc": SUGGESTION, "fix": {"range": [4, 9], "text": "initial"}}]
        }, {
            "ruleId": "prefer-const", "severity": 2, "message": "Use const for second.",
            "line": 2, "column": 5, "endLine": 2, "endColumn": 11,
            "fix": {"range": [16, 19], "text": "const"}
        }]}])
        .to_string(),
    );
    work.write(
        "eslint-fix.json",
        json!([{"messages": [], "output": ALL_FIXED}]).to_string(),
    );
    work.write("eslint.config.mjs", "export default [];\n");
    let script = work.write("eslint-worker.py", WORKER_SCRIPT);
    let root = work.root.clone();
    work.update(|view, _, _| {
        view.code_quality.eslint.command = Some(Box::new(move || tempest_process::Spec {
            program: "/usr/bin/python3".into(),
            args: vec![script.clone().into_os_string()],
            cwd: root.clone(),
            env: Vec::new(),
            env_remove: Vec::new(),
        }));
    });
}

fn run(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Path, DocumentId)) {
    with_server(cx, SERVER_SCRIPT, |work, server| {
        let script = fs::read_to_string(&server.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=",
            "capabilities=dict(codeActionProvider=True, executeCommandProvider=",
        );
        fs::write(&server.server, script).unwrap();
        let path = work.write("source.ts", SOURCE);
        fs::write(
            server.log.with_extension("jsonl.actions"),
            json!([{"title": SERVER_TITLE, "kind": "refactor.rewrite.arrow",
                "edit": {"documentChanges": [edit_file(&path, 1, "", None)]}}])
            .to_string(),
        )
        .unwrap();
        let id = work.open(&path);
        work.until("code actions are ready", |work| {
            work.read(|view, _| {
                view.intentions_target().is_some()
                    && view.lsp_versions.keys().any(|(_, key)| key.path() == path)
            })
        });
        test(work, &path, id);
    });
}

fn titles(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        let list = &view.intentions.as_ref().unwrap().list;
        list.rows
            .iter()
            .filter_map(|row| match row {
                Row::Action(index) => Some(list.entry(*index).title.clone()),
                Row::Section(_) => None,
            })
            .collect()
    })
}

fn wait_for_eslint(work: &mut Workbench) {
    work.until("ESLint and server rows settled", |work| {
        work.read(|view, _| {
            view.intentions
                .as_ref()
                .is_some_and(|popup| popup.list.loaded && !popup.list.eslint_loading)
        })
    });
}

fn wait_for_preview(work: &mut Workbench) {
    work.until("the ESLint diff is ready", |work| {
        work.read(|view, _| {
            matches!(
                view.intentions.as_ref().unwrap().preview,
                PreviewState::Ready(_)
            )
        })
    });
}

fn pids(work: &Workbench, file: &str) -> Vec<u32> {
    fs::read_to_string(work.root.join(file))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.parse().ok())
        .collect()
}

fn action_pids(work: &Workbench) -> Vec<u32> {
    pids(work, "actions-pids")
}

#[gpui::test]
fn opening_the_picker_again_reuses_pending_and_completed_lint(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        install_tool(work);
        let hold = work.write("eslint-wait", "");
        work.keys("alt-enter");
        work.until("first lint process started", |work| {
            !action_pids(work).is_empty()
        });
        work.update(|view, window, cx| view.open_intentions(window, cx));
        fs::remove_file(hold).unwrap();
        wait_for_eslint(work);
        assert_eq!(
            action_pids(work).len(),
            1,
            "reopening duplicated pending lint"
        );
        assert!(titles(work).iter().any(|title| title == FIRST_FIX));

        work.keys("escape down alt-enter");
        wait_for_eslint(work);
        let titles = titles(work);
        assert!(titles.iter().all(|title| title != FIRST_FIX));
        assert!(
            titles
                .iter()
                .any(|title| title.contains("Use const for second"))
        );
        assert_eq!(
            action_pids(work).len(),
            1,
            "reopening duplicated completed lint"
        );
    });
}

#[gpui::test]
fn reopening_the_picker_retries_failed_eslint_actions(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        install_tool(work);
        let failure = work.write("eslint-action-error", "");
        work.keys("alt-enter");
        wait_for_eslint(work);
        assert_eq!(titles(work), [SERVER_TITLE]);
        assert_eq!(action_pids(work).len(), 1);

        fs::remove_file(failure).unwrap();
        work.keys("escape alt-enter");
        wait_for_eslint(work);
        assert!(
            titles(work).iter().any(|title| title == FIRST_FIX),
            "reopening the unchanged file must retry ESLint"
        );
        assert_eq!(action_pids(work).len(), 2);
    });
}

#[gpui::test]
fn reopening_the_picker_retries_after_lint_blocks_the_worker_until_timeout(
    cx: &mut TestAppContext,
) {
    let executor = cx.executor().clone();
    run(cx, |work, path, _| {
        install_tool(work);
        let hold = work.write("hold-live-lint", "");
        let blocked = work.write("blocked.ts", SOURCE);
        work.open(&blocked);
        executor.advance_clock(Duration::from_secs(1));
        work.until(
            "the other document's lint did not block the worker",
            |work| work.root.join("lint-blocked").is_file(),
        );
        work.open(path);
        work.keys("alt-enter");
        let deadline = std::time::Instant::now() + FIX_LIMIT + Duration::from_secs(3);
        while work.read(|view, _| {
            let list = &view.intentions.as_ref().unwrap().list;
            !list.loaded || list.eslint_loading
        }) {
            assert!(
                std::time::Instant::now() < deadline,
                "picker did not time out"
            );
            std::thread::sleep(Duration::from_millis(10));
            work.settle();
        }
        assert_eq!(titles(work), [SERVER_TITLE]);
        assert!(action_pids(work).is_empty());

        fs::remove_file(hold).unwrap();
        work.keys("escape alt-enter");
        wait_for_eslint(work);
        assert!(
            titles(work).iter().any(|title| title == FIRST_FIX),
            "reopening after the timeout must retry ESLint"
        );
        assert_eq!(action_pids(work).len(), 1);
    });
}

#[gpui::test]
fn dismissing_the_picker_discards_its_request_and_keeps_the_worker(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        install_tool(work);
        let hold = work.write("eslint-wait", "");
        work.keys("alt-enter");
        work.until("action lint started", |work| !action_pids(work).is_empty());
        let pid = action_pids(work)[0];
        work.keys("escape");
        assert!(work.read(|view, _| view.intentions.is_none()));
        fs::remove_file(hold).unwrap();
        work.keys("alt-enter");
        wait_for_eslint(work);
        assert!(titles(work).iter().any(|title| title == FIRST_FIX));
        assert_eq!(action_pids(work), [pid, pid]);
        assert_eq!(pids(work, "eslint-worker-pids"), [pid]);
    });
}

#[test]
fn a_stale_eslint_selection_stays_empty_after_the_first_server_response() {
    use crate::state::intentions::ActionList;
    use tempest_lsp::code_action::Action;

    let mut list = ActionList::new(10, false);
    list.replace_eslint(
        vec![EslintAction {
            identity: "eslint:0".into(),
            title: FIRST_FIX.into(),
            fix: TextEdit {
                range: 0..3,
                text: "const".into(),
            },
        }],
        "",
    );
    assert_eq!(list.selected().unwrap().title, FIRST_FIX);
    list.replace_eslint(Vec::new(), "");
    assert!(list.selected().is_none());
    list.replace(
        vec![Action {
            title: SERVER_TITLE.into(),
            kind: Some("quickfix".into()),
            preferred: false,
            edit: None,
            command: None,
            raw: std::sync::Arc::new(serde_json::Value::Null),
        }],
        "",
    );
    assert!(list.loaded && list.get(0).is_some());
    assert!(list.selected().is_none());
}

#[gpui::test]
fn eslint_loads_on_open_after_server_rows_and_only_fixes_the_caret_line(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        install_tool(work);
        let hold = work.write("eslint-wait", "");
        assert!(!work.root.join("actions-input").exists());
        work.keys("alt-enter");
        work.until("ESLint placeholder and server rows", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.list.loaded && popup.list.eslint_loading)
            })
        });
        assert_eq!(titles(work), [SERVER_TITLE]);
        work.read(|view, _| {
            let popup = view.intentions.as_ref().unwrap();
            assert!(matches!(
                popup.list.rows.last(),
                Some(Row::Section(Section::Eslint))
            ));
        });
        fs::remove_file(hold).unwrap();
        wait_for_eslint(work);
        assert_eq!(titles(work), [SERVER_TITLE, FIRST_FIX, SUGGESTION, FIX_ALL]);
        work.read(|view, _| {
            let popup = view.intentions.as_ref().unwrap();
            assert_eq!(popup.list.selected().unwrap().title, SERVER_TITLE);
        });
        for input in ["actions-input", "fix-input"] {
            assert_eq!(fs::read_to_string(work.root.join(input)).unwrap(), SOURCE);
        }
    });
}

#[gpui::test]
fn stale_eslint_snapshot_drops_its_rows_and_cannot_apply(cx: &mut TestAppContext) {
    run(cx, |work, path, id| {
        install_tool(work);
        let hold = work.write("eslint-wait", "");
        work.keys("alt-enter");
        work.until("server is settled while ESLint is still running", |work| {
            work.root.join("actions-input").is_file()
                && work.read(|view, _| view.intentions.as_ref().unwrap().list.loaded)
        });
        work.update(|view, _, cx| {
            let doc = view.documents.active().unwrap();
            let selections = doc.selections.clone();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            view.apply_editor_transaction(
                Transaction::new(
                    vec![Change::new(end..end, "// unsaved\n")],
                    selections.clone(),
                    selections,
                ),
                EditKind::Isolated,
                cx,
            );
        });
        fs::remove_file(hold).unwrap();
        wait_for_eslint(work);
        assert_eq!(titles(work), [SERVER_TITLE]);
        assert_eq!(work.text(id), format!("{SOURCE}// unsaved\r\n"));
        assert_eq!(fs::read_to_string(path).unwrap(), SOURCE);
    });
}

#[gpui::test]
fn disabled_eslint_offers_no_rows_and_spawns_no_process(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        work.update(|view, _, cx| {
            let mut settings = view.settings.clone();
            settings.eslint_enabled = false;
            view.apply_settings(Ok(settings), cx);
        });
        install_tool(work);
        work.keys("alt-enter");
        wait_for_eslint(work);
        let started = !pids(work, "eslint-lint-pids").is_empty()
            || !pids(work, "eslint-worker-pids").is_empty()
            || work.read(|view, _| view.eslint_worker_pid().is_some());
        assert_eq!((titles(work), started), (vec![SERVER_TITLE.into()], false));
    });
}

#[gpui::test]
fn eslint_never_starts_in_an_untrusted_project(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        install_tool(work);
        work.update(|view, window, cx| {
            view.folder_trust.as_mut().unwrap().dont_trust();
            assert_eq!(view.server_trust(), Some(false));
            view.open_intentions(window, cx);
            view.open_refactor_picker(Mode::Refactor, window, cx);
        });
        work.settle();
        assert!(pids(work, "eslint-worker-pids").is_empty());
        assert!(pids(work, "eslint-lint-pids").is_empty());
        work.read(|view, _| assert!(view.intentions.is_none()));
    });
}

#[gpui::test]
fn missing_eslint_leaves_server_rows_and_no_error(cx: &mut TestAppContext) {
    run(cx, |work, _, _| {
        declare_tool(work);
        work.keys("alt-enter");
        wait_for_eslint(work);
        assert_eq!(titles(work), [SERVER_TITLE]);
        work.read(|view, _| assert!(view.dialog.is_none()));
    });
}

#[gpui::test]
fn eslint_fix_applies_and_replays_as_one_workspace_step(cx: &mut TestAppContext) {
    run(cx, |work, path, id| {
        install_tool(work);
        work.keys("alt-enter");
        wait_for_eslint(work);
        work.keys("down");
        wait_for_preview(work);
        work.keys("enter");
        for (keys, expected) in [
            ("", FIRST_FIXED),
            ("cmd-z", SOURCE),
            ("shift-cmd-z", FIRST_FIXED),
        ] {
            if !keys.is_empty() {
                work.keys(keys);
            }
            work.until("workspace edit updated editor and disk", |work| {
                work.text(id) == expected && fs::read_to_string(path).unwrap() == expected
            });
        }
    });
}

#[gpui::test]
fn eslint_picker_fix_and_problems_use_the_same_worker(cx: &mut TestAppContext) {
    use crate::eslint::ESLINT_SERVER;
    use crate::state::{dock::ToolWindowId, problems_window::ProblemNode};

    run(cx, |work, _, id| {
        install_tool(work);
        work.keys("alt-enter");
        wait_for_eslint(work);
        assert!(titles(work).iter().any(|title| title == FIRST_FIX));
        let pid = action_pids(work)[0];
        work.keys("escape");
        work.update(|view, window, cx| {
            view.show_tool_window(ToolWindowId::Problems, window, cx);
            view.eslint_document_saved(id, cx);
        });
        work.until("Problems should show the worker's diagnostics", |work| {
            work.read(|view, _| {
                let tree = view.problems_window.model.tree();
                tree.rows().iter().any(|row| {
                    matches!(
                        tree.get(&row.key),
                        Some(ProblemNode::Problem(problem))
                            if problem.diagnostic.server == ESLINT_SERVER
                                && problem.diagnostic.code.as_deref() == Some("prefer-const")
                                && problem.diagnostic.message == "Use const for first."
                    )
                })
            })
        });
        assert_eq!(pids(work, "eslint-worker-pids"), [pid]);
        for file in ["lint-pids", "fix-pids"] {
            let requests = pids(work, file);
            assert!(!requests.is_empty(), "{file}");
            assert!(requests.iter().all(|request| *request == pid), "{file}");
        }
        assert!(pids(work, "eslint-lint-pids").is_empty());
    });
}

#[gpui::test]
fn fix_all_previews_changes_throughout_the_file(cx: &mut TestAppContext) {
    run(cx, |work, path, id| {
        install_tool(work);
        work.keys("alt-enter");
        wait_for_eslint(work);
        for _ in 1..titles(work).len() {
            work.keys("down");
        }
        wait_for_preview(work);
        work.read(|view, _| {
            let PreviewState::Ready(prepared) = &view.intentions.as_ref().unwrap().preview else {
                panic!("expected prepared diff");
            };
            assert_eq!(prepared.plan.label, "ESLint: Fix all auto-fixable problems");
            let [file] = prepared.plan.files.as_slice() else {
                panic!("expected one edited file");
            };
            assert_eq!(file.key.path(), path);
            let mut model = prepared.model.as_ref().unwrap().borrow_mut();
            let diff = model.diff(0).unwrap();
            let lines: Vec<_> = diff
                .rows
                .iter()
                .flatten()
                .map(|line| std::str::from_utf8(&line.text).unwrap().trim())
                .collect();
            assert!(lines.contains(&"\u{feff}const first = 1;"));
            assert!(lines.contains(&"const second = 2;"));
        });
        assert_eq!(work.text(id), SOURCE);
        assert_eq!(fs::read_to_string(path).unwrap(), SOURCE);
        work.keys("enter");
        work.until("Fix all updated the whole file", |work| {
            work.text(id) == ALL_FIXED && fs::read_to_string(path).unwrap() == ALL_FIXED
        });
        work.keys("cmd-z");
        work.until("one undo restored both fixes", |work| {
            work.text(id) == SOURCE && fs::read_to_string(path).unwrap() == SOURCE
        });
    });
}

#[gpui::test]
fn refactor_this_numbers_the_merged_list_and_applies_an_eslint_suggestion(cx: &mut TestAppContext) {
    run(cx, |work, _, id| {
        install_tool(work);
        let hold = work.write("eslint-wait", "");
        work.keys("ctrl-t");
        work.until("Refactor This waits on ESLint before numbering", |work| {
            work.read(|view, _| {
                view.intentions.as_ref().is_some_and(|popup| {
                    popup.list.loaded && popup.list.eslint_loading && !popup.numbered()
                })
            })
        });
        fs::remove_file(hold).unwrap();
        wait_for_eslint(work);
        let titles = titles(work);
        assert_eq!(titles.first().unwrap(), SERVER_TITLE);
        assert_eq!(
            &titles[titles.len() - 3..],
            [FIRST_FIX, SUGGESTION, FIX_ALL]
        );
        work.read(|view, _| assert!(view.intentions.as_ref().unwrap().numbered()));
        work.keys(&(titles.len() - 1).to_string());
        work.until("the numbered ESLint suggestion applied", |work| {
            work.text(id) == SOURCE.replace("first", "initial")
        });
    });
}

#[gpui::test]
fn eslint_scenes_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let clock = cx.executor().clone();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (name, scene, loading) in [
            (
                "intentions-popup-eslint",
                RefactorScene::IntentionsEslint,
                false,
            ),
            (
                "intentions-popup-eslint-loading",
                RefactorScene::IntentionsEslintLoading,
                true,
            ),
        ] {
            assert!(find(name).unwrap().steps.contains(&Step::Refactor(scene)));
            work.update(|view, window, cx| view.arrange_refactor_scene(scene, window, cx));
            work.until(name, |work| {
                clock.advance_clock(Duration::from_millis(10));
                work.read(|view, _| view.refactor_scene_ready(scene))
            });
            let visible = if loading {
                "intentions-section-2"
            } else {
                "intentions-action-3"
            };
            assert!(work.bounds(visible).is_some());
            work.read(|view, _| {
                let popup = view.intentions.as_ref().unwrap();
                assert_eq!(popup.list.eslint_loading, loading);
            });
        }
    }
}
