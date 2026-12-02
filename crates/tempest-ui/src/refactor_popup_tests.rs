use crate::{
    actions,
    refactor_test_support::{Workbench, edit_file, with_server},
    state::{
        actions::ActionId,
        documents::DocumentId,
        intentions::{ActionList, EslintAction, Row, Section},
        lsp::tests::Fixture,
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{BackgroundExecutor, EntityInputHandler, TestAppContext};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

const SOURCE: &str = "function area() { return 2 * 3; }\n";
const ACTIONS: &str = "textDocument/codeAction";
const EXECUTE: &str = "workspace/executeCommand";
const CHANGE: &str = "textDocument/didChange";
const PREPARE: &str = "textDocument/prepareRename";
const RENAME: &str = "textDocument/rename";
const SCRIPT: &str = r#"
    if method in ('textDocument/didOpen', 'textDocument/didChange'):
        version = message['params']['textDocument']['version']
    if method == 'textDocument/codeAction':
        automatic = message['params']['context']['triggerKind'] == 2
        suffix = '.auto' if automatic and os.path.exists(log + '.auto') else '.actions'
        if not automatic and os.path.exists(log + '.hold'):
            for _ in range(100):
                if not os.path.exists(log + '.hold'):
                    break
                launch_clock.sleep(.01)
        with open(log + suffix) as source:
            send(dict(id=message['id'], result=json.load(source)))
    if method == 'workspace/executeCommand':
        request, args = message['params']['arguments']
        with open(log + '.extract') as source:
            result = json.load(source)[args['action']]
        send(dict(id=message['id'], result=result))
    if method == 'textDocument/prepareRename':
        send(dict(id=message['id'], result=dict(
            start=dict(line=1, character=6), end=dict(line=1, character=11))))
    if method == 'textDocument/documentHighlight':
        send(dict(id=message['id'], result=[]))
    if method == 'textDocument/rename':
        with open(log + '.rename') as source:
            edit = json.load(source)
        edit['documentChanges'][0]['textDocument']['version'] = version
        send(dict(id=message['id'], result=edit))
"#;

fn data(fixture: &Fixture, suffix: &str, value: Value) {
    fs::write(
        fixture.log.with_extension(format!("jsonl.{suffix}")),
        value.to_string(),
    )
    .unwrap();
}

fn wire(fixture: &Fixture, method: &str) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|frame| frame["method"] == method)
        .collect()
}

fn run(
    cx: &mut TestAppContext,
    source: &str,
    test: impl FnOnce(&mut Workbench, &Fixture, &Path, DocumentId, &BackgroundExecutor),
) {
    let clock = cx.executor().clone();
    with_server(cx, SCRIPT, |work, fixture| {
        let script = fs::read_to_string(&fixture.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction']))",
            "capabilities=dict(codeActionProvider=True, renameProvider=dict(prepareProvider=True),              documentHighlightProvider=True, executeCommandProvider=dict(commands=['_typescript.applyRefactoring', 'typescript.tsserverRequest']))",
        );
        fs::write(&fixture.server, script).unwrap();
        data(fixture, "actions", json!([]));
        let path = work.write("editor.ts", source);
        let id = work.open(&path);
        work.until(
            "the code action server must acknowledge the open file",
            |work| {
                work.read(|view, _| {
                    ActionId::RefactorThis
                        .spec()
                        .enabled(&view.action_context(), true)
                        && view.lsp_versions.keys().any(|(_, key)| key.path() == path)
                })
            },
        );
        test(work, fixture, &path, id, &clock);
    });
}

fn inline(path: &Path, source: &str, title: &str, kind: &str, replacement: &str) -> Value {
    let line_length = source.trim_end_matches('\n').encode_utf16().count();
    json!({
        "title": title,
        "kind": kind,
        "edit": {"documentChanges": [edit_file(path, line_length as u32, replacement, None)]}
    })
}

fn extraction(path: &Path, title: &str, kind: &str, scope: &str) -> Value {
    json!({
        "title": title,
        "kind": kind,
        "command": {
            "title": title,
            "command": "_typescript.applyRefactoring",
            "arguments": [{
                "file": path, "startLine": 1, "startOffset": 26, "endLine": 1, "endOffset": 31,
                "refactor": "Extract Symbol", "action": scope
            }]
        }
    })
}

fn ts_edit(path: &Path, before: &str, after: &str) -> Value {
    json!({"edits": [{
        "fileName": path,
        "textChanges": [{
            "start": {"line": 1, "offset": 1},
            "end": {"line": 1, "offset": before.trim_end_matches('\n').encode_utf16().count() + 1},
            "newText": after
        }]
    }]})
}

fn scoped_actions(path: &Path) -> Value {
    json!([
        extraction(
            path,
            "Extract to module constant",
            "refactor.extract.constant",
            "constant_scope_2"
        ),
        extraction(
            path,
            "Extract to local constant",
            "refactor.extract.constant",
            "constant_scope_0"
        ),
        extraction(
            path,
            "Extract to local function",
            "refactor.extract.function",
            "function_scope_0"
        ),
        extraction(
            path,
            "Extract to enclosing function",
            "refactor.extract.function",
            "function_scope_1"
        ),
        extraction(
            path,
            "Extract to module function",
            "refactor.extract.function",
            "function_scope_2"
        )
    ])
}

fn open(work: &mut Workbench) {
    work.keys("ctrl-t");
    work.until("Refactor This did not receive its rows", |work| {
        work.read(|view, _| {
            view.intentions
                .as_ref()
                .is_some_and(|popup| popup.numbered())
        })
    });
}

fn titles(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        let list = &view.intentions.as_ref().unwrap().list;
        list.rows
            .iter()
            .filter_map(|row| match row {
                Row::Action(index) => Some(list.entry(*index).title.clone()),
                _ => None,
            })
            .collect()
    })
}

fn invoked(fixture: &Fixture) -> Vec<Value> {
    wire(fixture, ACTIONS)
        .into_iter()
        .filter(|frame| frame["params"]["context"]["triggerKind"] == 1)
        .collect()
}

#[gpui::test]
fn digits_are_inserted_into_a_nonempty_refactor_filter(cx: &mut TestAppContext) {
    run(cx, SOURCE, |work, fixture, path, id, _| {
        data(
            fixture,
            "actions",
            json!([inline(
                path,
                SOURCE,
                "Convert to ES2015",
                "refactor.rewrite.arrow",
                "changed"
            )]),
        );
        open(work);
        assert!(
            titles(work)
                .iter()
                .any(|title| title == "Convert to ES2015")
        );
        work.keys("e s 2 0 1 5");
        assert_eq!(
            work.read(|view, _| view.intentions.as_ref().map(|popup| popup.input.text())),
            Some("es2015".to_owned())
        );
        assert_eq!(titles(work), ["Convert to ES2015"]);
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn ctrl_t_groups_scopes_and_requests_invoked_refactorings_only(cx: &mut TestAppContext) {
    run(cx, SOURCE, |work, fixture, path, _, _| {
        let mut rows = scoped_actions(path).as_array().unwrap().clone();
        rows.extend([
            inline(path, SOURCE, "Fix spacing", "quickfix", "const area = 6;"),
            inline(
                path,
                SOURCE,
                "Inline function",
                "refactor.inline.function",
                "",
            ),
        ]);
        data(fixture, "actions", json!(rows));
        open(work);
        assert_eq!(invoked(fixture).len(), 1);
        assert_eq!(
            invoked(fixture)[0]["params"]["context"]["only"],
            json!(["refactor"])
        );
        assert_eq!(
            titles(work),
            [
                "Extract Constant…",
                "Extract Function…",
                "Rename Symbol…",
                "Move File…",
                "Copy File…",
                "Introduce Field…",
                "Change Signature…",
                "Safe Delete…",
            ]
        );
        assert!(work.bounds("refactor-picker-heading").is_some());
        work.keys("f u n c");
        assert_eq!(titles(work), ["Extract Function…"]);
        work.keys("enter");
        assert_eq!(
            titles(work),
            [
                "Extract to local function",
                "Extract to enclosing function",
                "Extract to module function",
            ]
        );
        assert!(work.bounds("intentions-filter").is_none());
        work.keys("escape");
        assert_eq!(titles(work), ["Extract Function…"]);
    });
}

fn direct_scope(cx: &mut TestAppContext, chord: &str, scope: &str, result: &str) {
    run(cx, SOURCE, |work, fixture, path, id, _| {
        data(fixture, "actions", scoped_actions(path));
        data(
            fixture,
            "extract",
            json!({
                "constant_scope_0": ts_edit(path, SOURCE, "function area() { const six = 2 * 3; return six; }"),
                "constant_scope_2": ts_edit(path, SOURCE, "const SIX = 2 * 3;\nfunction area() { return SIX; }"),
            }),
        );
        if chord == "alt-cmd-c" {
            work.keys("cmd-f alt-cmd-c");
            assert!(work.read(|view, _| view.find.as_ref().unwrap().options.case_sensitive));
            assert!(invoked(fixture).is_empty());
            work.update(|view, window, cx| view.focus_editor(window, cx));
            work.settle();
        }
        work.keys(chord);
        work.until("the direct extract did not apply", |work| {
            work.text(id) == result
        });
        let requests = wire(fixture, EXECUTE);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["params"]["arguments"][0], "getEditsForRefactor");
        assert_eq!(requests[0]["params"]["arguments"][1]["action"], scope);
    });
}

#[gpui::test]
fn extract_variable_picks_the_innermost_scope(cx: &mut TestAppContext) {
    direct_scope(
        cx,
        "alt-cmd-v",
        "constant_scope_0",
        "function area() { const six = 2 * 3; return six; }\n",
    );
}

#[gpui::test]
fn extract_constant_picks_the_outermost_scope(cx: &mut TestAppContext) {
    direct_scope(
        cx,
        "alt-cmd-c",
        "constant_scope_2",
        "const SIX = 2 * 3;\nfunction area() { return SIX; }\n",
    );
}

#[gpui::test]
fn extract_function_asks_for_scope_and_applies_the_chosen_edit(cx: &mut TestAppContext) {
    run(cx, SOURCE, |work, fixture, path, id, clock| {
        let result = "function product() { return 2 * 3; }\nfunction area() { return product(); }";
        data(fixture, "actions", scoped_actions(path));
        data(
            fixture,
            "extract",
            json!({
                "function_scope_2": ts_edit(path, SOURCE, result)
            }),
        );
        work.keys("alt-cmd-m");
        work.until("the function scope chooser did not open", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.list.is_scope())
            })
        });
        assert_eq!(
            titles(work),
            [
                "Extract to local function",
                "Extract to enclosing function",
                "Extract to module function",
            ]
        );
        assert!(work.bounds("intentions-filter").is_none());
        work.keys("down down enter");
        work.until("choosing module scope did not extract", |work| {
            clock.advance_clock(Duration::from_millis(120));
            work.text(id) == format!("{result}\n")
        });
        let requests = wire(fixture, EXECUTE);
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["params"]["arguments"][1]["action"],
            "function_scope_2"
        );
    });
}

fn apply_action(
    cx: &mut TestAppContext,
    source: &str,
    kind: &str,
    result: &str,
    action: Option<ActionId>,
) {
    run(cx, source, |work, fixture, path, id, clock| {
        data(
            fixture,
            "actions",
            json!([inline(path, source, "Rewrite code", kind, result)]),
        );
        if let Some(action) = action {
            work.update(|_, window, cx| window.dispatch_action(actions::action(action), cx));
            work.settle();
        } else {
            open(work);
            work.keys("1");
        }
        work.until("server action did not apply its own edit", |work| {
            clock.advance_clock(Duration::from_millis(120));
            work.text(id) == format!("{result}\n")
        });
        assert_eq!(
            invoked(fixture)[0]["params"]["context"]["only"],
            json!(["refactor"])
        );
        assert!(wire(fixture, EXECUTE).is_empty());
    });
}

#[gpui::test]
fn extract_type_alias_applies_a_server_edit(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "let person: { name: string };\n",
        "refactor.extract.type",
        "type Person = { name: string };\nlet person: Person;",
        Some(ActionId::ExtractTypeAlias),
    );
}

#[gpui::test]
fn extract_interface_applies_a_server_edit(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "let person: { name: string };\n",
        "refactor.extract.interface",
        "interface Person { name: string }\nlet person: Person;",
        Some(ActionId::ExtractInterface),
    );
}

#[gpui::test]
fn inline_variable_applies_a_server_edit(cx: &mut TestAppContext) {
    run(
        cx,
        "const six = 6; console.log(six);\n",
        |work, fixture, path, id, _| {
            data(
                fixture,
                "actions",
                json!([inline(
                    path,
                    "const six = 6; console.log(six);\n",
                    "Inline variable",
                    "refactor.inline.variable",
                    "console.log(6);"
                )]),
            );
            work.keys("alt-cmd-n");
            work.until("inline variable did not apply", |work| {
                work.text(id) == "console.log(6);\n"
            });
        },
    );
}

#[gpui::test]
fn convert_default_export_to_named_applies_a_server_edit(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "export default function area() {}\n",
        "refactor.rewrite.export.named",
        "export function area() {}",
        Some(ActionId::ConvertExport),
    );
}

#[gpui::test]
fn convert_named_export_to_default_applies_a_server_edit(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "export function area() {}\n",
        "refactor.rewrite.export.default",
        "export default function area() {}",
        Some(ActionId::ConvertExport),
    );
}

#[gpui::test]
fn convert_parameters_to_destructured_object_applies_a_server_edit(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "function sum(a: number, b: number) { return a + b; }\n",
        "refactor.rewrite.parameters.toDestructured",
        "function sum({a, b}: {a: number; b: number}) { return a + b; }",
        Some(ActionId::ConvertParametersToObject),
    );
}

#[gpui::test]
fn convert_function_to_arrow_applies_a_server_edit_from_refactor_this(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "const area = function () { return 6; };\n",
        "refactor.rewrite.function.arrow",
        "const area = () => 6;",
        None,
    );
}

#[gpui::test]
fn inline_function_has_a_notice_even_when_the_menu_is_disabled_by_the_probe(
    cx: &mut TestAppContext,
) {
    run(cx, SOURCE, |work, fixture, path, id, clock| {
        data(
            fixture,
            "actions",
            json!([inline(
                path,
                SOURCE,
                "Inline function",
                "refactor.inline.function",
                ""
            )]),
        );
        work.until(
            "the fresh caret probe must disable Inline but keep Refactor This",
            |work| {
                clock.advance_clock(Duration::from_millis(250));
                work.read(|view, _| {
                    let context = view.action_context();
                    !ActionId::InlineSymbol.spec().enabled(&context, true)
                        && ActionId::RefactorThis.spec().enabled(&context, true)
                })
            },
        );
        work.keys("alt-cmd-n");
        work.until("inline function must explain its unavailability", |work| {
            work.read(|view, _| {
                view.dialog.as_ref().is_some_and(|dialog| {
                    dialog.body == "Inline Function is not available for this symbol"
                })
            })
        });
        assert_eq!(invoked(fixture).len(), 1);
        assert!(wire(fixture, EXECUTE).is_empty());
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn the_list_refresh_preserves_action_identity_and_leaves_a_vanished_selection_inert(
    cx: &mut TestAppContext,
) {
    run(cx, SOURCE, |work, fixture, path, id, clock| {
        let action = |title| {
            inline(
                path,
                SOURCE,
                title,
                "refactor.rewrite.function.arrow",
                "const x = () => 6;",
            )
        };
        data(
            fixture,
            "auto",
            json!([action("First"), action("Selected")]),
        );
        data(
            fixture,
            "actions",
            json!([action("Inserted"), action("First"), action("Selected")]),
        );
        let hold = fixture.log.with_extension("jsonl.hold");
        work.until(
            "automatic actions did not populate the caret cache",
            |work| {
                clock.advance_clock(Duration::from_millis(250));
                work.read(|view, _| view.action_context().refactor_families.is_some())
            },
        );
        fs::write(&hold, "").unwrap();
        work.keys("ctrl-t down");
        assert_eq!(
            titles(work),
            [
                "First",
                "Selected",
                "Rename Symbol…",
                "Move File…",
                "Copy File…",
                "Introduce Field…",
                "Change Signature…",
                "Safe Delete…",
            ]
        );
        assert!(work.read(|view, _| !view.intentions.as_ref().unwrap().numbered()));
        work.keys("2");
        assert_eq!(work.text(id), SOURCE);
        fs::remove_file(&hold).unwrap();
        work.until("invoked refresh did not settle", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.numbered())
            })
        });
        assert_eq!(
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .unwrap()
                    .list
                    .selected()
                    .unwrap()
                    .title
                    .clone()
            }),
            "Selected"
        );
        work.keys("escape");
        data(
            fixture,
            "actions",
            json!([action("First"), action("New row at index two")]),
        );
        fs::write(&hold, "").unwrap();
        work.keys("ctrl-t down");
        fs::remove_file(&hold).unwrap();
        work.until("the second refresh did not settle", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.numbered())
            })
        });
        work.keys("enter");
        clock.advance_clock(Duration::from_millis(120));
        work.settle();
        assert!(work.read(|view, _| view.intentions.as_ref().unwrap().list.selected().is_none()));
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn extract_syncs_its_pending_change_then_joins_linked_rename_for_undo_and_redo(
    cx: &mut TestAppContext,
) {
    let source = "const label = 'tiếng 😀';\n";
    let extracted = "const label = 'tiếng 😀';\nconst local = label;";
    let renamed = "const label = 'tiếng 😀';\nconst greeting = label;\n";
    run(cx, source, |work, fixture, path, id, _| {
        data(
            fixture,
            "actions",
            json!([extraction(
                path,
                "Extract to constant",
                "refactor.extract.constant",
                "constant_scope_0"
            )]),
        );
        let mut reply = ts_edit(path, source, extracted);
        reply["renameFilename"] = json!(path);
        reply["renameLocation"] = json!({"line": 2, "offset": 7});
        data(fixture, "extract", json!({"constant_scope_0": reply}));
        let mut edit = edit_file(path, 11, "greeting", None);
        edit["edits"][0]["range"] = json!({
            "start": {"line": 1, "character": 6}, "end": {"line": 1, "character": 11}
        });
        data(fixture, "rename", json!({"documentChanges": [edit]}));
        work.keys("alt-cmd-v");
        work.until(
            "the delivered rename location must start linked editing",
            |work| work.read(|view, _| view.rename.holds(id)),
        );
        let selected = work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            doc.buffer
                .as_ref()
                .unwrap()
                .slice(doc.selections.selections[0].range())
                .unwrap()
                .to_string()
        });
        assert_eq!(selected, "local");
        work.update(|view, window, cx| view.replace_text_in_range(None, "greeting", window, cx));
        work.keys("enter");
        work.until("rename must finish and flush its actual edit", |work| {
            !work.read(|view, _| view.file_operation || view.rename.holds(id))
                && wire(fixture, CHANGE).len() == 2
        });
        let frames: Vec<_> = fixture
            .messages()
            .into_iter()
            .filter(|frame| matches!(frame["method"].as_str(), Some(CHANGE | PREPARE | RENAME)))
            .collect();
        assert_eq!(
            frames
                .iter()
                .map(|f| f["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [CHANGE, PREPARE, RENAME, CHANGE]
        );
        assert_eq!(
            frames[1]["params"]["position"],
            json!({"line": 1, "character": 6})
        );
        assert_eq!(frames[2]["params"]["newName"], "greeting");
        assert_eq!(frames[3]["params"]["contentChanges"][0]["text"], "greeting");
        assert_eq!(work.text(id), renamed);
        assert_eq!(fs::read_to_string(path).unwrap(), renamed);
        work.keys("cmd-z");
        work.until(
            "one undo must remove extraction and rename from disk",
            |work| work.text(id) == source && fs::read_to_string(path).unwrap() == source,
        );
        work.keys("shift-cmd-z");
        work.until(
            "one redo must restore the final renamed extraction",
            |work| work.text(id) == renamed && fs::read_to_string(path).unwrap() == renamed,
        );
    });
}

fn check_ime(cx: &mut TestAppContext, key: &str, committed: &str, marked: bool) {
    run(cx, SOURCE, |work, fixture, path, id, _| {
        data(
            fixture,
            "actions",
            json!([inline(
                path,
                SOURCE,
                "Extract tiếng",
                "refactor.extract.type",
                ""
            )]),
        );
        open(work);
        work.mark("tiếng");
        work.keys(key);
        work.read(|view, _| {
            let input = view.text_target().expect("Refactor This filter lost focus");
            assert_eq!(input.buffer.serialize(), committed);
            assert_eq!(
                input.composition().map(|mark| mark.text.as_str()),
                marked.then_some("tiếng")
            );
        });
        assert_eq!(work.text(id), SOURCE);
        assert!(work.bounds("intentions-filter").is_some());
    });
}

#[gpui::test]
fn enter_commits_only_the_refactor_filter_mark(cx: &mut TestAppContext) {
    check_ime(cx, "enter", "tiếng", false);
}

#[gpui::test]
fn escape_clears_only_the_refactor_filter_mark(cx: &mut TestAppContext) {
    check_ime(cx, "escape", "", false);
}

#[gpui::test]
fn tab_keeps_the_refactor_filter_mark_and_focus(cx: &mut TestAppContext) {
    check_ime(cx, "tab", "", true);
}

#[gpui::test]
fn refactor_scenes_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let clock = cx.executor().clone();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (name, kind, selector) in [
            (
                "refactor-this",
                RefactorScene::RefactorThis,
                "refactor-picker-heading",
            ),
            (
                "refactor-this-filter-telex",
                RefactorScene::RefactorThisTelex,
                "intentions-filter",
            ),
            (
                "refactor-scope-chooser",
                RefactorScene::RefactorScopeChooser,
                "intentions-action-2",
            ),
            (
                "refactor-unavailable",
                RefactorScene::RefactorUnavailable,
                "dialog-body",
            ),
        ] {
            assert!(find(name).unwrap().steps.contains(&Step::Refactor(kind)));
            work.update(|view, window, cx| view.arrange_refactor_scene(kind, window, cx));
            work.until(name, |work| {
                clock.advance_clock(Duration::from_millis(10));
                work.read(|view, _| view.refactor_scene_ready(kind))
            });
            assert!(work.bounds(selector).is_some(), "{name}");
            assert_eq!(
                work.bounds("intentions-filter").is_some(),
                matches!(
                    kind,
                    RefactorScene::RefactorThis | RefactorScene::RefactorThisTelex
                )
            );
        }
    }
}

#[gpui::test]
fn convert_arrow_to_function_applies_a_server_edit_from_refactor_this(cx: &mut TestAppContext) {
    apply_action(
        cx,
        "const area = () => 6;\n",
        "refactor.rewrite.function.anonymous",
        "const area = function () { return 6; };",
        None,
    );
}

#[test]
fn local_refactoring_survives_eslint_reload_and_late_server_rows() {
    let mut list = ActionList::new(12, false);
    let local = ActionId::IntroduceField;
    let eslint = || EslintAction {
        identity: "eslint:semi".into(),
        title: "Add semicolon".into(),
        fix: tempest_format::TextEdit {
            range: 0..0,
            text: ";".into(),
        },
    };
    list.local.push(local);
    list.replace(Vec::new(), "");
    assert_eq!(list.selected().unwrap().local, Some(local));
    assert!(!list.replace_eslint(vec![eslint()], ""));
    list.replace(
        vec![tempest_lsp::code_action::Action {
            title: "Server extract".into(),
            kind: Some("refactor.extract.type".into()),
            preferred: false,
            edit: Some(tempest_lsp::workspace_edit::parse(&json!({"changes": {}})).unwrap()),
            command: None,
            raw: json!({"edit": {"changes": {}}}).into(),
        }],
        "",
    );
    let sections: Vec<_> = list
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Section(section) => Some(*section),
            _ => None,
        })
        .collect();
    assert_eq!(
        sections,
        [Section::Extract, Section::MoreRefactorings, Section::Eslint]
    );
    assert_eq!(list.selected().unwrap().local, Some(local));
    assert!(!list.replace_eslint(vec![eslint()], ""));
    assert_eq!(list.selected().unwrap().local, Some(local));
}

#[gpui::test]
fn accepting_a_local_refactoring_during_preview_dispatches_its_action(cx: &mut TestAppContext) {
    run(cx, SOURCE, |work, fixture, _, id, _| {
        open(work);
        work.keys("i n t r o d u c e");
        assert_eq!(titles(work), ["Introduce Field…"]);
        work.update(|view, window, cx| {
            view.intentions.as_mut().unwrap().preview = crate::intentions::PreviewState::Loading;
            let enter = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            assert!(view.intentions_key(&enter, window, cx));
            assert!(view.intentions.is_none());
            assert_eq!(view.popup_action, Some(ActionId::IntroduceField));
            assert!(!view.rename.holds(id));
        });
        assert!(wire(fixture, PREPARE).is_empty());
        assert!(wire(fixture, RENAME).is_empty());
    });
}
