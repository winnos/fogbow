use crate::{
    foundation::Foundation,
    intentions::PreviewState,
    refactor_test_support::{Workbench, edit_file, with_server},
    state::{
        intentions::{Row, Section},
        lsp::tests::Fixture,
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{BackgroundExecutor, TestAppContext};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tempest_lsp::code_action::EditSource;
use tempest_text::{Change, EditKind, Transaction};

const TEXT: &str = "const old = old;\n";
const TS_REQUEST: &str = "typescript.tsserverRequest";
const APPLY_REFACTOR: &str = "_typescript.applyRefactoring";
const SCRIPT: &str = r#"
    if method == 'textDocument/didOpen' and os.path.exists(log + '.diagnostics'):
        doc = message['params']['textDocument']
        with open(log + '.diagnostics') as source:
            send(dict(method='textDocument/publishDiagnostics', params=dict(
                uri=doc['uri'], version=doc['version'], diagnostics=json.load(source))))
    if method == 'textDocument/codeAction':
        with open(log + '.actions') as source:
            send(dict(id=message['id'], result=json.load(source)))
    if method == 'codeAction/resolve':
        with open(log + '.resolve') as source:
            send(dict(id=message['id'], result=json.load(source)))
    if method == 'workspace/executeCommand':
        if message['params']['command'] == 'typescript.tsserverRequest':
            with open(log + '.ts') as source:
                send(dict(id=message['id'], **json.load(source)))
        else:
            execute = message['id']
            with open(log + '.edit') as source:
                send(dict(id='apply', method='workspace/applyEdit',
                          params=dict(label='Apply Extract', edit=json.load(source))))
    if message.get('id') == 'apply' and method is None:
        if message['result']['applied'] and os.path.exists(log + '.second'):
            with open(log + '.second') as source:
                send(dict(id='second', method='workspace/applyEdit',
                          params=dict(label='Second follow-up', edit=json.load(source))))
        else:
            send(dict(id=execute, result=None))
    if message.get('id') == 'second' and method is None:
        send(dict(id=execute, result=None))
"#;

fn fixture(
    cx: &mut TestAppContext,
    test: impl FnOnce(&mut Workbench, &Fixture, &BackgroundExecutor),
) {
    let clock = cx.executor().clone();
    with_server(cx, SCRIPT, |work, server| {
        let source = fs::read_to_string(&server.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction']))",
            "capabilities=dict(codeActionProvider=dict(resolveProvider=True), \
             executeCommandProvider=dict(commands=['_typescript.applyRefactoring', 'typescript.tsserverRequest', 'example.followup']))",
        );
        fs::write(&server.server, source).unwrap();
        test(work, server, &clock);
    });
}

fn data(server: &Fixture, name: &str, value: Value) {
    fs::write(
        server.log.with_extension(format!("jsonl.{name}")),
        value.to_string(),
    )
    .unwrap();
}

fn wire(server: &Fixture, method: &str) -> Vec<Value> {
    server
        .messages()
        .into_iter()
        .filter(|frame| frame["method"] == method)
        .collect()
}

fn commands(server: &Fixture, name: &str) -> Vec<Value> {
    wire(server, "workspace/executeCommand")
        .into_iter()
        .filter(|frame| frame["params"]["command"] == name)
        .collect()
}

fn code_action(title: &str, kind: &str, edit: Value) -> Value {
    json!({"title": title, "kind": kind, "edit": edit})
}

fn inline(path: &Path, title: &str, kind: &str, replacement: &str) -> Value {
    code_action(
        title,
        kind,
        json!({"documentChanges": [edit_file(path, 5, replacement, None)]}),
    )
}

fn ts_action(path: &Path, title: &str, scope: &str) -> Value {
    json!({"title":title, "kind":"refactor.extract.constant", "command":{
        "title":title, "command":APPLY_REFACTOR, "arguments":[{
            "file":path, "startLine":1, "startOffset":7, "endLine":1, "endOffset":10,
            "refactor":"Extract Symbol", "action":scope, "extension":{"nested":[1,null]}
        }]
    }})
}

fn source(work: &mut Workbench, path: &Path) -> crate::state::documents::DocumentId {
    let id = work.open(path);
    work.until(
        "code action capability and open document acknowledgement",
        |work| {
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                view.lsp_status
                    .connection
                    .as_ref()
                    .is_some_and(|conn| conn.capabilities.code_action.is_some())
                    && view.lsp_versions.iter().any(|((_, key), (local, _))| {
                        doc.key() == Some(key) && *local == doc.version
                    })
            })
        },
    );
    id
}

fn popup(view: &Foundation) -> &crate::intentions::IntentionsPopup {
    view.intentions.as_ref().expect("context actions popup")
}

fn open_popup(work: &mut Workbench) {
    work.keys("alt-enter");
    work.until("context actions were not received", |work| {
        work.read(|view, _| {
            view.intentions
                .as_ref()
                .is_some_and(|popup| popup.list.loaded)
        })
    });
}

fn ready(work: &mut Workbench, clock: &BackgroundExecutor) {
    work.until("change preview was not delivered", |work| {
        clock.advance_clock(Duration::from_millis(15));
        work.read(|view, _| matches!(popup(view).preview, PreviewState::Ready(_)))
    });
}

fn sections(work: &Workbench) -> Vec<Section> {
    work.read(|view, _| {
        popup(view)
            .list
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Section(section) => Some(*section),
                Row::Action(_) => None,
            })
            .collect()
    })
}

fn titles(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        let list = &popup(view).list;
        list.rows
            .iter()
            .filter_map(|row| match row {
                Row::Action(index) => Some(list.entry(*index).title.clone()),
                Row::Section(_) => None,
            })
            .collect()
    })
}

#[gpui::test]
fn a_typescript_document_still_gets_its_own_intentions(cx: &mut TestAppContext) {
    fixture(cx, |work, server, _| {
        let path = work.write("a.ts", TEXT);
        source(work, &path);
        data(
            server,
            "actions",
            json!([inline(&path, "TypeScript fix", "quickfix", "let")]),
        );
        open_popup(work);
        assert!(titles(work).iter().any(|title| title == "TypeScript fix"));
        assert_eq!(wire(server, "textDocument/codeAction").len(), 1);
    });
}

fn selection(work: &Workbench) -> Option<String> {
    work.read(|view, _| popup(view).list.selected().map(|entry| entry.title.clone()))
}

fn diff(work: &Workbench) -> (EditSource, Vec<String>) {
    work.read(|view, _| {
        let PreviewState::Ready(prepared) = &popup(view).preview else {
            panic!("missing prepared preview");
        };
        let mut model = prepared.model.as_ref().unwrap().borrow_mut();
        let diff = model.diff(0).unwrap();
        let rows = diff
            .rows
            .iter()
            .flatten()
            .map(|line| String::from_utf8_lossy(&line.text).trim_end().to_owned())
            .collect();
        (prepared.plan.source, rows)
    })
}

#[gpui::test]
fn preferred_fixes_lead_sections_and_duplicate_or_disabled_actions_are_dropped(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server, _| {
        let path = work.write("source.ts", format!("{TEXT}const later = 1;\n"));
        let diagnostics = json!([
            {"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},
             "severity":4,"message":"A hint further along the caret line","data":{"id":7}},
            {"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}},
             "severity":1,"message":"An error on the next line"}
        ]);
        data(server, "diagnostics", diagnostics.clone());
        let mut hint = inline(&path, "Fix hint", "quickfix", "let");
        hint["isPreferred"] = json!(true);
        hint["diagnostics"] = json!([{"severity":4}]);
        let mut error = inline(&path, "Fix error", "quickfix", "let");
        error["isPreferred"] = json!(true);
        error["diagnostics"] = json!([{"severity":1}]);
        let fix = inline(&path, "Fix declaration", "quickfix", "var");
        let mut disabled = inline(&path, "Disabled", "quickfix", "let");
        disabled["disabled"] = json!({"reason":"No longer applies"});
        data(
            server,
            "actions",
            json!([
                inline(&path, "Organize imports", "source.organizeImports", "var"),
                hint,
                fix.clone(),
                fix,
                error,
                disabled,
                inline(&path, "Inline function", "refactor.inline.function", "var"),
                inline(
                    &path,
                    "Inline declaration",
                    "refactor.inline.variable",
                    "let"
                ),
                inline(
                    &path,
                    "Rewrite declaration",
                    "refactor.rewrite.arrow",
                    "var"
                ),
            ]),
        );
        source(work, &path);
        work.until("fake diagnostics did not reach the workbench", |work| {
            work.read(|view, _| view.documents.active().unwrap().diagnostics.entries.len() == 2)
        });
        open_popup(work);
        assert_eq!(
            sections(work),
            [
                Section::Preferred,
                Section::QuickFix,
                Section::Inline,
                Section::Rewrite,
                Section::Source
            ]
        );
        assert_eq!(
            titles(work),
            [
                "Fix error",
                "Fix hint",
                "Fix declaration",
                "Inline declaration",
                "Rewrite declaration",
                "Organize imports",
            ]
        );
        assert!(work.bounds("intentions-section-0").is_some());
        let requests = wire(server, "textDocument/codeAction");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["params"]["context"]["triggerKind"], 1);
        assert!(requests[0]["params"]["context"].get("only").is_none());
        assert_eq!(
            requests[0]["params"]["range"]["start"],
            json!({"line":0,"character":0})
        );
        let sent = requests[0]["params"]["context"]["diagnostics"]
            .as_array()
            .unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["range"], diagnostics[0]["range"]);
        assert_eq!(sent[0]["severity"], 4);
        assert_eq!(sent[0]["data"], json!({"id":7}));
    });
}

#[gpui::test]
fn typing_filters_in_section_order_and_mouse_selects_a_change(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([
                inline(
                    &path,
                    "Rewrite declaration",
                    "refactor.rewrite.arrow",
                    "var"
                ),
                inline(&path, "Fix return type", "quickfix", "let"),
                inline(&path, "Fix declaration", "quickfix", "let"),
            ]),
        );
        let id = source(work, &path);
        open_popup(work);
        work.keys("d e c l");
        assert_eq!(sections(work), [Section::QuickFix, Section::Rewrite]);
        assert_eq!(titles(work), ["Fix declaration", "Rewrite declaration"]);
        work.click("intentions-action-1");
        ready(work, clock);
        assert_eq!(selection(work).as_deref(), Some("Rewrite declaration"));
        assert_eq!(diff(work).1, ["const old = old;", "var old = old;"]);
        assert_eq!(work.text(id), TEXT);
    });
}

#[gpui::test]
fn arrows_preview_inline_resolved_and_tsserver_edits(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let unresolved = json!({"title":"Resolve declaration","kind":"quickfix","data":{"key":42}});
        data(
            server,
            "actions",
            json!([
                inline(&path, "Fix declaration", "quickfix", "let"),
                unresolved.clone(),
                ts_action(&path, "Extract in module scope", "constant_scope_0")
            ]),
        );
        data(
            server,
            "resolve",
            inline(&path, "Resolve declaration", "quickfix", "var"),
        );
        data(
            server,
            "ts",
            json!({"result":{"edits":[{"fileName":path,"textChanges":[{
                "start":{"line":1,"offset":7}, "end":{"line":1,"offset":10}, "newText":"local"
            }]}]}}),
        );
        let id = source(work, &path);
        open_popup(work);
        clock.advance_clock(Duration::from_millis(119));
        work.settle();
        assert!(work.read(|view, _| matches!(popup(view).preview, PreviewState::Loading)));
        ready(work, clock);
        assert_eq!(
            diff(work),
            (
                EditSource::Inline,
                vec![TEXT.trim_end().into(), "let old = old;".into()]
            )
        );
        work.keys("down");
        ready(work, clock);
        assert_eq!(
            diff(work),
            (
                EditSource::Resolved,
                vec![TEXT.trim_end().into(), "var old = old;".into()]
            )
        );
        assert_eq!(wire(server, "codeAction/resolve")[0]["params"], unresolved);
        work.keys("down");
        ready(work, clock);
        assert_eq!(
            diff(work),
            (
                EditSource::TsserverRequest,
                vec![TEXT.trim_end().into(), "const local = old;".into()]
            )
        );
        let lookups = commands(server, TS_REQUEST);
        assert_eq!(lookups.len(), 1);
        assert_eq!(
            lookups[0]["params"]["arguments"],
            json!([
                "getEditsForRefactor",
                ts_action(&path, "Extract in module scope", "constant_scope_0")["command"]["arguments"]
                    [0]
            ])
        );
        work.keys("enter");
        work.until("the previewed text was not applied", |work| {
            work.text(id) == "const local = old;\n"
        });
        assert_eq!(commands(server, TS_REQUEST).len(), 1);
        assert!(commands(server, APPLY_REFACTOR).is_empty());
    });
}

#[gpui::test]
fn bad_tsserver_previews_refuse_the_unsafe_command(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([
                inline(&path, "Keep declaration", "quickfix", "let"),
                ts_action(&path, "Extract in module scope", "constant_scope_0")
            ]),
        );
        data(
            server,
            "edit",
            json!({"documentChanges":[edit_file(&path, 5, "let", None)]}),
        );
        let id = source(work, &path);
        for response in [
            json!({"error":{"code":-32603,"message":"Internal error"}}),
            json!({"result":null}),
            json!({"result":{"edits":"x"}}),
            json!({"result":{"success":false,"message":"Refactor failed"}}),
            json!({"result":{"type":"response","success":true,"body":{
                "notApplicableReason":"Selection changed",
                "edits":[{"fileName":path,"textChanges":[{
                    "start":{"line":1,"offset":7}, "end":{"line":1,"offset":10}, "newText":"local"
                }]}]
            }}}),
        ] {
            data(server, "ts", response);
            open_popup(work);
            work.keys("down");
            work.until("preview should report the invalid reply", |work| {
                clock.advance_clock(Duration::from_millis(15));
                work.read(|view, _| matches!(popup(view).preview, PreviewState::Error(_)))
            });
            work.keys("enter");
            assert!(work.read(|view, _| view.dialog.is_some() && view.refactor.preview.is_none()));
            assert!(commands(server, APPLY_REFACTOR).is_empty());
            assert_eq!(work.text(id), TEXT);
            work.keys("escape");
        }
    });
}

fn change_version(work: &mut Workbench) {
    work.update(|view, _, cx| {
        let doc = view.documents.active().unwrap();
        let selections = doc.selections.clone();
        let end = doc.buffer.as_ref().unwrap().len_bytes();
        view.apply_editor_transaction(
            Transaction::new(
                vec![Change::new(end..end, "\n")],
                selections.clone(),
                selections,
            ),
            EditKind::Isolated,
            cx,
        );
    });
}

#[gpui::test]
fn stale_selection_requests_actions_again_and_keeps_the_surviving_identity(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let a = inline(&path, "First fix", "quickfix", "var");
        let old_b = inline(&path, "Chosen fix", "quickfix", "never");
        let b = inline(&path, "Chosen fix", "quickfix", "let");
        data(server, "actions", json!([a, old_b]));
        let id = source(work, &path);
        open_popup(work);
        work.keys("down");
        assert_eq!(selection(work).as_deref(), Some("Chosen fix"));
        change_version(work);
        data(
            server,
            "actions",
            json!([inline(&path, "New fix", "quickfix", "new"), a, b]),
        );
        work.keys("enter");
        work.until("fresh rows should be adopted", |work| {
            titles(work).len() == 3
        });
        assert_eq!(selection(work).as_deref(), Some("Chosen fix"));
        assert_eq!(wire(server, "textDocument/codeAction").len(), 2);
        assert_eq!(work.text(id), format!("{TEXT}\n"));
        ready(work, clock);
        work.keys("enter");
        work.until("the refreshed selected action was not applied", |work| {
            work.text(id) == "let old = old;\n\n"
        });
    });
}

#[gpui::test]
fn vanished_selection_leaves_enter_inert_and_never_delivers_old_arguments(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let fix = inline(&path, "Fix declaration", "quickfix", "var");
        data(
            server,
            "actions",
            json!([
                fix,
                ts_action(&path, "Extract in module scope", "constant_scope_0")
            ]),
        );
        let id = source(work, &path);
        open_popup(work);
        work.keys("down");
        assert_eq!(selection(work).as_deref(), Some("Extract in module scope"));
        change_version(work);
        data(server, "actions", json!([fix]));
        work.keys("enter");
        work.until("fresh rows should be adopted", |work| {
            titles(work).len() == 1
        });
        clock.advance_clock(Duration::from_millis(240));
        work.keys("enter");
        assert_eq!(selection(work), None);
        assert_eq!(work.text(id), format!("{TEXT}\n"));
        assert_eq!(wire(server, "textDocument/codeAction").len(), 2);
        assert!(wire(server, "workspace/executeCommand").is_empty());
        work.keys("down");
        assert_eq!(selection(work).as_deref(), Some("Fix declaration"));
    });
}

#[gpui::test]
fn multiple_scopes_use_a_separate_filterable_chooser(cx: &mut TestAppContext) {
    fixture(cx, |work, server, _| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([
                ts_action(&path, "Extract in function scope", "constant_scope_0"),
                ts_action(&path, "Extract in module scope", "constant_scope_1")
            ]),
        );
        source(work, &path);
        open_popup(work);
        assert_eq!(titles(work), ["Extract Constant…"]);
        assert!(wire(server, "workspace/executeCommand").is_empty());
        work.keys("enter");
        assert_eq!(
            titles(work),
            ["Extract in function scope", "Extract in module scope"]
        );
        work.keys("m o d");
        assert_eq!(titles(work), ["Extract in module scope"]);
        work.keys("escape");
        assert_eq!(titles(work), ["Extract Constant…"]);
    });
}

#[gpui::test]
fn multi_file_preview_link_opens_the_existing_refactor_tab(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let other = work.write("other.ts", TEXT);
        data(
            server,
            "actions",
            json!([code_action(
                "Update declarations",
                "quickfix",
                json!({"documentChanges": [edit_file(&path, 5, "let", None),
                edit_file(&other, 5, "var", None)]})
            )]),
        );
        let id = source(work, &path);
        open_popup(work);
        ready(work, clock);
        work.click("intentions-open-preview");
        work.until("Refactor Preview did not open", |work| {
            work.read(|view, _| {
                view.dock
                    .showing(crate::state::dock::ToolWindowId::RefactorPreview)
            })
        });
        assert_eq!(work.text(id), TEXT);
        assert_eq!(fs::read_to_string(other).unwrap(), TEXT);
    });
}

#[gpui::test]
fn enter_applies_the_quick_fix_in_one_workspace_undo_step(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([inline(&path, "Fix declaration", "quickfix", "let")]),
        );
        let id = source(work, &path);
        open_popup(work);
        ready(work, clock);
        work.keys("enter");
        work.until("quick fix was not applied", |work| {
            work.text(id) == "let old = old;\n"
        });
        work.until("applying a quick fix did not settle", |work| {
            work.read(|view, _| !view.file_operation)
        });
        work.keys("cmd-z");
        work.until("one undo did not restore the declaration", |work| {
            work.text(id) == TEXT
        });
        assert!(wire(server, "workspace/executeCommand").is_empty());
    });
}

#[gpui::test]
fn alt_enter_dispatches_by_find_focus_and_ctrl_cmd_g_selects_from_the_editor(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server, _| {
        let path = work.write("source.ts", "old old old");
        data(
            server,
            "actions",
            json!([inline(&path, "Fix declaration", "quickfix", "let")]),
        );
        source(work, &path);
        work.keys("cmd-f alt-enter");
        assert_eq!(work.read(|view, _| view.editor_selection_count()), 3);
        assert!(wire(server, "textDocument/codeAction").is_empty());
        work.keys("cmd-f");
        work.update(|view, window, cx| view.focus_editor(window, cx));
        work.settle();
        open_popup(work);
        assert!(work.read(|view, _| view.find_open()));
        work.keys("escape ctrl-cmd-g");
        assert_eq!(work.read(|view, _| view.editor_selection_count()), 3);
        assert!(work.read(|view, _| !view.find_open() && view.intentions.is_none()));
    });
}

fn check_ime(cx: &mut TestAppContext, key: &str, visible: &str, marked: bool) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([inline(&path, "Add tiếng label", "quickfix", "let")]),
        );
        let id = source(work, &path);
        open_popup(work);
        ready(work, clock);
        work.mark("tiếng");
        assert!(work.read(|view, _| view.text_target().unwrap().composition().is_some()));
        work.keys(key);
        work.read(|view, _| {
            let input = view
                .text_target()
                .expect("filter field should stay focused");
            assert_eq!(input.text(), visible);
            assert_eq!(input.composition().is_some(), marked);
            assert_eq!(
                input.buffer.serialize(),
                if key == "enter" { "tiếng" } else { "" }
            );
            assert!(view.intentions_input_focused());
        });
        assert_eq!(work.text(id), TEXT);
        assert!(work.bounds("intentions-filter").is_some());
    });
}

#[gpui::test]
fn enter_commits_the_filter_mark_without_applying(cx: &mut TestAppContext) {
    check_ime(cx, "enter", "tiếng", false);
}

#[gpui::test]
fn escape_clears_the_filter_mark_without_closing(cx: &mut TestAppContext) {
    check_ime(cx, "escape", "", false);
}

#[gpui::test]
fn tab_keeps_the_filter_mark_without_moving_focus(cx: &mut TestAppContext) {
    check_ime(cx, "tab", "tiếng", true);
}

#[gpui::test]
fn all_four_context_action_scenes_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let clock = cx.executor().clone();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (name, kind, selector) in [
            (
                "intentions-popup",
                RefactorScene::Intentions,
                "commit-preview-line-1",
            ),
            (
                "intentions-popup-filter-telex",
                RefactorScene::IntentionsTelex,
                "intentions-filter",
            ),
            (
                "intentions-popup-multi-file",
                RefactorScene::IntentionsMultiFile,
                "intentions-open-preview",
            ),
            (
                "intentions-popup-no-preview",
                RefactorScene::IntentionsUnavailable,
                "intentions-preview-unavailable",
            ),
        ] {
            assert!(find(name).unwrap().steps.contains(&Step::Refactor(kind)));
            work.update(|view, window, cx| view.arrange_refactor_scene(kind, window, cx));
            work.until(name, |work| {
                clock.advance_clock(Duration::from_millis(10));
                work.read(|view, _| view.refactor_scene_ready(kind))
            });
            assert!(work.bounds("intentions-popup").is_some(), "{name}");
            assert!(work.bounds("intentions-preview").is_some(), "{name}");
            assert!(work.bounds(selector).is_some(), "{name} {selector}");
            if kind == RefactorScene::IntentionsTelex {
                assert_eq!(
                    work.read(|view, _| popup(view).input.composition().unwrap().text.clone()),
                    "tiếng"
                );
            }
        }
    }
}

#[gpui::test]
fn the_side_preview_leaves_no_gap_beside_the_action_list(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let clock = cx.executor().clone();
    let mut work = Workbench::new(&root, cx);
    let kind = RefactorScene::Intentions;
    work.update(|view, window, cx| view.arrange_refactor_scene(kind, window, cx));
    work.until("intentions-popup", |work| {
        clock.advance_clock(Duration::from_millis(10));
        work.read(|view, _| view.refactor_scene_ready(kind))
    });
    let list = work.bounds("intentions-popup").unwrap();
    let preview = work.bounds("intentions-preview").unwrap();
    let beside = preview.left() == list.right() || preview.right() == list.left();
    let stacked = preview.top() == list.bottom() || preview.bottom() == list.top();
    assert!(
        beside || stacked,
        "editor text shows between list {list:?} and preview {preview:?}"
    );
}

#[gpui::test]
fn five_thousand_actions_paint_only_the_visible_rows(cx: &mut TestAppContext) {
    fixture(cx, |work, server, _| {
        let path = work.write("source.ts", TEXT);
        let actions = (0..5_000)
            .map(|index| {
                inline(
                    &path,
                    &format!("Fix declaration {index:04}"),
                    "quickfix",
                    "let",
                )
            })
            .collect();
        data(server, "actions", Value::Array(actions));
        source(work, &path);
        open_popup(work);
        assert_eq!(titles(work).len(), 5_000);
        let rows = work.read(|_, cx| cx.global::<ThemeAdapter>().scales.metric.picker_max_rows);
        let painted = (0..64)
            .filter(|index| {
                let selector: &'static str =
                    Box::leak(format!("intentions-action-{index}").into_boxed_str());
                work.bounds(selector).is_some()
            })
            .count();
        assert!(painted >= 1);
        assert!(
            painted as f32 <= rows + 2.0,
            "painted {painted} rows for a {rows}-row list"
        );
        assert!(work.bounds("intentions-action-4999").is_none());
    });
}

fn check_scope_chooser_ime(cx: &mut TestAppContext, key: &str, visible: &str, marked: bool) {
    fixture(cx, |work, server, _| {
        let path = work.write("source.ts", TEXT);
        data(
            server,
            "actions",
            json!([
                ts_action(&path, "Extract in function scope", "constant_scope_0"),
                ts_action(&path, "Extract in module scope", "constant_scope_1")
            ]),
        );
        let id = source(work, &path);
        open_popup(work);
        work.keys("enter");
        let scopes = ["Extract in function scope", "Extract in module scope"];
        assert_eq!(titles(work), scopes);
        work.mark("tiếng");
        work.keys(key);
        work.read(|view, _| {
            let input = view
                .text_target()
                .expect("the scope filter should stay focused");
            assert_eq!(input.text(), visible);
            assert_eq!(input.composition().is_some(), marked);
            assert!(view.intentions_input_focused());
        });
        if key == "escape" {
            assert_eq!(titles(work), scopes);
        }
        assert!(commands(server, APPLY_REFACTOR).is_empty());
        assert_eq!(work.text(id), TEXT);
        if marked {
            work.keys("escape");
        }
        work.keys("escape");
        assert_eq!(titles(work), ["Extract Constant…"]);
    });
}

#[gpui::test]
fn scope_chooser_enter_commits_the_filter_mark_without_applying(cx: &mut TestAppContext) {
    check_scope_chooser_ime(cx, "enter", "tiếng", false);
}

#[gpui::test]
fn scope_chooser_escape_clears_the_filter_mark_and_stays_open(cx: &mut TestAppContext) {
    check_scope_chooser_ime(cx, "escape", "", false);
}

#[gpui::test]
fn scope_chooser_tab_keeps_the_filter_mark(cx: &mut TestAppContext) {
    check_scope_chooser_ime(cx, "tab", "tiếng", true);
}

#[gpui::test]
fn advertised_followup_runs_after_the_primary_commit_and_shares_undo(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let mut action = inline(&path, "Fix declaration", "quickfix", "let");
        action["command"] = json!({"title":"Finish the fix","command":"example.followup"});
        data(server, "actions", json!([action]));
        data(
            server,
            "edit",
            json!({
                "documentChanges":[edit_file(&path, 3, "var", None)]
            }),
        );
        let id = source(work, &path);
        open_popup(work);
        ready(work, clock);
        assert!(commands(server, "example.followup").is_empty());
        work.keys("enter");
        work.until("follow-up did not stage its edit", |work| {
            work.read(|view, _| {
                view.refactor.preview.is_some()
                    && view.dock.visible_on(crate::state::dock::Side::Bottom)
            })
        });
        assert_eq!(work.text(id), "let old = old;\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "let old = old;\n");
        work.keys("cmd-enter");
        assert_eq!(work.apply_response(server), json!({"applied":true}));
        assert_eq!(work.text(id), "var old = old;\n");
        assert_eq!(commands(server, "example.followup").len(), 1);
        work.keys("cmd-z");
        assert_eq!(work.text(id), TEXT);
        assert_eq!(fs::read_to_string(&path).unwrap(), TEXT);
        work.keys("shift-cmd-z");
        assert_eq!(work.text(id), "var old = old;\n");
    });
}

#[gpui::test]
fn resolved_action_refuses_offsets_from_an_older_open_member(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let other = work.write("other.ts", "old;");
        let origin = work.write("origin.ts", TEXT);
        let other_id = source(work, &other);
        source(work, &origin);
        data(
            server,
            "actions",
            json!([{
                "title": "Fix other", "kind": "quickfix", "data": {"offset": 0}
            }]),
        );
        data(
            server,
            "resolve",
            code_action(
                "Fix other",
                "quickfix",
                json!({
                    "documentChanges": [edit_file(&other, 3, "fix", None)]
                }),
            ),
        );
        open_popup(work);
        assert!(wire(server, "codeAction/resolve").is_empty());
        work.update(|view, _, cx| {
            let doc = view.documents.get_mut(other_id).unwrap();
            let selections = doc.selections.clone();
            let tx = Transaction::new(
                vec![Change::new(0..0, "new;")],
                selections.clone(),
                selections,
            );
            doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
            view.sync_language_server(cx);
        });
        work.until("resolved action did not settle", |work| {
            clock.advance_clock(Duration::from_millis(15));
            work.read(|view, _| {
                matches!(
                    popup(view).preview,
                    PreviewState::Ready(_) | PreviewState::Error(_)
                )
            })
        });
        work.keys("enter");
        work.until("action confirmation did not settle", |work| {
            work.read(|view, _| !view.file_operation)
        });
        assert_eq!(work.text(other_id), "new;old;");
        assert_eq!(fs::read_to_string(other).unwrap(), "old;");
        assert_eq!(wire(server, "codeAction/resolve").len(), 1);
    });
}

#[gpui::test]
fn additional_followup_is_refused_before_opening_a_preview(cx: &mut TestAppContext) {
    fixture(cx, |work, server, clock| {
        let path = work.write("source.ts", TEXT);
        let first = work.write("first.ts", "old");
        let second = work.write("second.ts", "old");
        let mut action = inline(&path, "Fix declaration", "quickfix", "let");
        action["command"] = json!({"title":"Finish the fix","command":"example.followup"});
        data(server, "actions", json!([action]));
        data(
            server,
            "edit",
            json!({"documentChanges":[edit_file(&first, 3, "new", None)]}),
        );
        data(
            server,
            "second",
            json!({"documentChanges":[edit_file(&second, 3, "new", None)]}),
        );
        let id = source(work, &path);
        open_popup(work);
        ready(work, clock);
        work.keys("enter");
        work.until("first follow-up did not stage its edit", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        work.keys("cmd-enter");
        assert_eq!(work.apply_response(server), json!({"applied": true}));
        work.until("second follow-up was neither refused nor staged", |work| {
            server
                .messages()
                .iter()
                .any(|frame| frame["id"] == "second")
                || work.read(|view, _| view.refactor.preview.is_some())
        });
        assert!(
            work.read(|view, _| view.refactor.preview.is_none()),
            "second follow-up opened a preview"
        );
        let reply = server
            .messages()
            .into_iter()
            .find(|frame| frame["id"] == "second")
            .unwrap();
        assert_eq!(reply["result"]["applied"], false);
        assert!(
            reply["result"]["failureReason"]
                .as_str()
                .unwrap()
                .contains("one follow-up edit")
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "new");
        assert_eq!(fs::read_to_string(&second).unwrap(), "old");
        work.until("additional follow-up refusal was not shown", |work| {
            work.read(|view, _| {
                view.dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.body.contains("one follow-up edit"))
            })
        });
        work.keys("escape cmd-z");
        assert_eq!(work.text(id), TEXT);
        assert_eq!(fs::read_to_string(first).unwrap(), "old");
    });
}
