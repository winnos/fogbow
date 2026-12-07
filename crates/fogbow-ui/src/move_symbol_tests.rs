use crate::{
    foundation::Foundation,
    intentions::PreviewState,
    refactor_test_support::{Workbench, with_server},
    state::{
        actions::ActionId,
        intentions::{Row, Section},
        lsp::tests::Fixture,
        move_symbol,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Bounds, EntityInputHandler, TestAppContext, point, size};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

const SOURCE: &str = "export function area() { return 6; }\n";
const NESTED: &str = "export function outer() { const local = 1; return local; }\n";
const MOVE: &str = "refactor.move.file";
const NEW: &str = "refactor.move.newFile";
const EXECUTE: &str = "workspace/executeCommand";
const SCRIPT: &str = r#"
    if method == 'textDocument/codeAction':
        automatic = message['params']['context']['triggerKind'] == 2
        suffix = '.automatic' if automatic and os.path.exists(log + '.automatic') else '.actions'
        with open(log + suffix) as source:
            send(dict(id=message['id'], result=json.load(source)))
    if method == 'workspace/executeCommand':
        with open(log + '.edits') as source:
            edits = json.load(source)
        if os.path.exists(log + '.hold'):
            import time
            open(log + '.waiting', 'w').close()
            deadline = time.monotonic() + 20
            while not os.path.exists(log + '.release') and time.monotonic() < deadline:
                time.sleep(0.01)
        send(dict(id=message['id'], result=edits))
"#;

fn data(fixture: &Fixture, suffix: &str, value: Value) {
    fs::write(
        fixture.log.with_extension(format!("jsonl.{suffix}")),
        value.to_string(),
    )
    .unwrap();
}

fn move_action(path: &Path, kind: &str) -> Value {
    let (title, refactor) = if kind == MOVE {
        ("Move to file", "Move to file")
    } else {
        ("Move to a new file", "Move to a new file")
    };
    json!({
        "title": title,
        "kind": kind,
        "command": {
            "title": title,
            "command": "_typescript.applyRefactoring",
            "arguments": [{
                "file": path, "startLine": 1, "startOffset": 17, "endLine": 1, "endOffset": 17,
                "refactor": refactor, "action": refactor
            }]
        }
    })
}

fn run(
    cx: &mut TestAppContext,
    kinds: &[&str],
    test: impl FnOnce(&mut Workbench, &Fixture, &Path),
) {
    run_at(cx, kinds, SOURCE, "area", test);
}

fn run_at(
    cx: &mut TestAppContext,
    kinds: &[&str],
    text: &str,
    name: &str,
    test: impl FnOnce(&mut Workbench, &Fixture, &Path),
) {
    with_server(cx, SCRIPT, |work, fixture| {
        let script = fs::read_to_string(&fixture.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction']))",
            "capabilities=dict(codeActionProvider=True, executeCommandProvider=dict(commands=['_typescript.applyRefactoring', 'typescript.tsserverRequest']))",
        );
        fs::write(&fixture.server, script).unwrap();
        let path = work.write("shapes.ts", text);
        data(
            fixture,
            "actions",
            Value::Array(kinds.iter().map(|kind| move_action(&path, kind)).collect()),
        );
        if kinds.is_empty() {
            data(fixture, "automatic", json!([move_action(&path, MOVE)]));
        }
        data(fixture, "edits", json!({"edits": []}));
        work.open(&path);
        wait_for_source(work, &path);
        let caret = text.find(name).unwrap();
        work.update(|view, _, cx| view.select_at(caret, false, false, cx));
        test(work, fixture, &path);
    });
}

fn wait_for_source(work: &mut Workbench, path: &Path) {
    work.until("the code action server acknowledges the source", |work| {
        work.read(|view, _| {
            ActionId::RefactorThis
                .spec()
                .enabled(&view.action_context(), true)
                && view.lsp_versions.keys().any(|(_, key)| key.path() == path)
        })
    });
}

#[gpui::test]
fn f6_opens_the_chooser_when_move_to_file_is_the_only_choice(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, _, _| {
        work.write("geometry.ts", "export const point = 1;\n");
        open_chooser(work);
        assert_eq!(rows(work), [move_symbol::NEW_FILE, "geometry.ts"]);
        assert!(work.bounds("move-symbol").is_some());
    });
}

fn ready(work: &mut Workbench) {
    work.until("the destination index and query are ready", |work| {
        work.read(|view, _| {
            view.move_symbol().is_some() && !view.popup.as_ref().unwrap().state.items.is_empty()
        })
    });
}

fn open_chooser(work: &mut Workbench) {
    work.keys("f6");
    ready(work);
}

fn open_refactor(work: &mut Workbench) {
    work.keys("ctrl-t");
    work.until("Refactor This has the invoked rows", |work| {
        work.read(|view, _| {
            view.intentions
                .as_ref()
                .is_some_and(|popup| popup.numbered())
        })
    });
}

fn rows(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        state
            .filtered
            .iter()
            .map(|item| state.items[item.index].text.clone())
            .collect()
    })
}

fn query(work: &mut Workbench, text: &str) {
    work.visual.simulate_input(text);
    work.until("the destination filter is current", |work| {
        work.read(|view, _| view.popup.as_ref().unwrap().state.query() == text)
    });
}

fn execute(fixture: &Fixture) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|message| message["method"] == EXECUTE)
        .collect()
}

fn assert_message(work: &mut Workbench, message: &str) {
    work.until(message, |work| {
        work.read(|view, _| {
            view.move_symbol()
                .and_then(|session| session.message.as_deref())
                == Some(message)
        })
    });
    assert!(work.bounds("move-symbol-message").is_some());
}

#[gpui::test]
fn refactor_this_lists_move_to_file_with_a_destination_hint_and_no_preview_request(
    cx: &mut TestAppContext,
) {
    let clock = cx.executor().clone();
    run(cx, &[MOVE, NEW], |work, fixture, _| {
        open_refactor(work);
        work.read(|view, _| {
            let popup = view.intentions.as_ref().unwrap();
            let titles = popup
                .list
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Action(index) => Some(popup.list.entry(*index).title.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                titles,
                [
                    "Move to File…",
                    "Move to a new file",
                    "Move File…",
                    "Copy File…",
                    "Introduce Field…",
                    "Change Signature…",
                    "Safe Delete…",
                ]
            );
            assert!(matches!(
                popup.list.rows[0],
                Row::Section(Section::Refactor)
            ));
            assert!(matches!(
                popup.preview,
                PreviewState::Hint("Choose a destination file")
            ));
        });
        clock.advance_clock(Duration::from_millis(250));
        work.settle();
        assert!(execute(fixture).is_empty());
        work.keys("1");
        ready(work);
    });
}

#[gpui::test]
fn enter_on_move_to_file_opens_the_chooser_over_typescript_and_javascript_files(
    cx: &mut TestAppContext,
) {
    run(cx, &[MOVE], |work, _, _| {
        work.write("geometry.ts", "export const point = 1;\n");
        work.write("components.tsx", "export const icon = () => null;\n");
        work.write("screen.js", "export const screen = 1;\n");
        work.write("ambient.d.ts", "export declare const ambient: number;\n");
        work.write("readme.md", "Notes\n");
        work.write("skip.ts", "export const skip = 1;\n");
        work.write("tsconfig.json", r#"{"exclude":["skip.ts"]}"#);
        open_refactor(work);
        work.keys("enter");
        ready(work);
        assert_eq!(
            rows(work),
            [move_symbol::NEW_FILE, "components.tsx", "geometry.ts"]
        );
        query(work, "unmatched");
        assert!(rows(work).is_empty());
        assert!(work.bounds("move-symbol-empty").is_some());
    });
}

#[gpui::test]
fn f6_offers_the_servers_new_file_row_when_move_to_file_is_not_listed(cx: &mut TestAppContext) {
    run(cx, &[NEW], |work, _, _| {
        work.keys("f6");
        work.until("the server's own new file action is offered", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .and_then(|popup| popup.list.selected())
                    .is_some_and(|entry| entry.title == "Move to a new file")
            })
        });
        assert!(work.read(|view, _| view.move_symbol().is_none()));
    });
}

#[gpui::test]
fn f6_reports_unavailable_when_no_move_is_listed(cx: &mut TestAppContext) {
    run(cx, &[], |work, _, _| {
        work.keys("f6");
        work.until("Move Symbol reports unavailability", |work| {
            work.read(|view, _| {
                view.dialog.as_ref().is_some_and(|dialog| {
                    dialog.body == "Move Symbol is not available at the caret"
                })
            })
        });
        assert!(work.read(|view, _| view.move_symbol().is_none()));
    });
}

#[gpui::test]
fn invoked_move_rows_are_hidden_at_a_local_name(cx: &mut TestAppContext) {
    run_at(cx, &[MOVE, NEW], NESTED, "local", |work, fixture, _| {
        open_refactor(work);
        work.read(|view, _| {
            let list = &view.intentions.as_ref().unwrap().list;
            assert!(list.rows.iter().all(|row| {
                match row {
                    Row::Action(index) => list
                        .entry(*index)
                        .choices
                        .iter()
                        .all(|action| !matches!(action.kind.as_deref(), Some(MOVE | NEW))),
                    _ => true,
                }
            }));
        });
        work.keys("escape f6");
        work.until(
            "Move Symbol reports unavailability at the local name",
            |work| {
                work.read(|view, _| {
                    view.dialog.as_ref().is_some_and(|dialog| {
                        dialog.body == "Move Symbol is not available at the caret"
                    })
                })
            },
        );
        assert!(execute(fixture).is_empty());
    });
}

#[gpui::test]
fn a_relative_wildcard_export_conflict_uses_the_open_buffer(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, source| {
        work.write("geometry.ts", "export * from './barrel.js';\n");
        work.write(
            "barrel.ts",
            "export * from './geometry.js';\nexport * from './other.js';\n",
        );
        let other = work.write("other.ts", "export const point = 1;\n");
        work.open(&other);
        work.keys("cmd-a");
        work.visual
            .simulate_input("export function area() { return 8; }");
        work.open(source);
        let caret = SOURCE.find("area").unwrap();
        work.update(|view, _, cx| view.select_at(caret, false, false, cx));
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_message(work, "area is already exported in geometry.ts");
        assert!(execute(fixture).is_empty());
    });
}

#[gpui::test]
fn wildcard_exports_ignore_bare_packages_private_names_and_defaults(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, source| {
        let destination = work.write(
            "geometry.ts",
            "export * from 'other';\nexport * from './private.js';\nexport * from './default.js';\n",
        );
        work.write("other.ts", "export function area() {}");
        work.write("private.ts", "function area() {}");
        work.write("default.ts", "export default function area() {}");
        reply_with_move(fixture, source, &destination, false);
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_preview(work, fixture, &destination);
    });
}

#[gpui::test]
fn editing_a_pending_new_path_discards_the_old_reply(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, source| {
        open_chooser(work);
        work.keys("enter");
        let old = work.root.join("area.ts");
        reply_with_move(fixture, source, &old, true);
        data(fixture, "hold", Value::Null);
        work.keys("enter");
        let waiting = fixture.log.with_extension("jsonl.waiting");
        work.until("the first move reply is held by the server", |_| {
            waiting.is_file()
        });
        work.keys("cmd-a");
        work.visual.simulate_input("renamed.ts");
        work.settle();
        let stopped_while_waiting = work.bounds("move-symbol-message").is_none();

        let renamed = work.root.join("renamed.ts");
        reply_with_move(fixture, source, &renamed, true);
        work.keys("enter");
        data(fixture, "release", Value::Null);

        work.until("a move preview opens", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        let requests = execute(fixture);
        assert_eq!(requests.len(), 2, "the changed path must submit a new move");
        assert_eq!(
            requests[1]["params"]["arguments"][1]["interactiveRefactorArguments"]["targetFile"],
            json!(renamed)
        );
        assert!(stopped_while_waiting);
        work.click("refactor-preview-apply");
        applied(work);
        assert_eq!(fs::read_to_string(&renamed).unwrap(), SOURCE);
        assert!(!old.exists());
    });
}

fn has_mark(view: &Foundation) -> bool {
    view.line_input.as_ref().unwrap().composition().is_some()
}

fn assert_painted_mark(work: &mut Workbench, range: std::ops::Range<usize>) {
    work.update(|view, window, cx| {
        let mark = view
            .bounds_for_range(range, view.input.line_bounds.unwrap(), window, cx)
            .unwrap();
        let a = cx.global::<ThemeAdapter>();
        let hairline = length(a.scales.border.hairline);
        let underline = Bounds::new(
            point(mark.origin.x, mark.bottom() - hairline),
            size(mark.size.width, hairline),
        );
        let snapped = Bounds::from_corners(
            window.pixel_snap_point(underline.origin),
            window.pixel_snap_point(underline.bottom_right()),
        )
        .scale(window.scale_factor());
        assert!(
            window.painted_quads().iter().any(|quad| {
                quad.background == color(a.theme.color.text_primary).into()
                    && quad.bounds == snapped
            }),
            "the composing text has a painted underline"
        );
    });
}

#[gpui::test]
fn the_chooser_filter_takes_telex_input_and_enter_escape_tab_act_on_the_mark_only(
    cx: &mut TestAppContext,
) {
    run(cx, &[MOVE], |work, fixture, _| {
        work.write("bộ.ts", "export const marked = 1;\n");
        work.write("boat.ts", "export const boat = 1;\n");
        open_chooser(work);
        query(work, "b");
        let original = rows(work);
        work.mark("ộ");
        assert_painted_mark(work, 1..2);
        assert_eq!(rows(work), original);
        work.keys("tab");
        assert!(work.read(|view, _| has_mark(view)));
        work.keys("escape");
        assert!(!work.read(|view, _| has_mark(view)));
        assert_eq!(rows(work), original);
        work.mark("ộ");
        work.keys("enter");
        work.until("the committed filter is matched", |work| {
            work.read(|view, _| view.popup.as_ref().unwrap().state.query() == "bộ")
        });
        assert!(!work.read(|view, _| has_mark(view)));
        assert!(rows(work).iter().any(|path| path == "bộ.ts"));
        assert!(execute(fixture).is_empty());
    });
}

fn reply_with_move(fixture: &Fixture, source: &Path, target: &Path, create: bool) {
    let start = if create {
        json!({"line": 0, "offset": 0})
    } else {
        json!({"line": 2, "offset": 1})
    };
    data(
        fixture,
        "edits",
        json!({
            "edits": [
                {"fileName": source, "textChanges": [{
                    "start": {"line": 1, "offset": 1},
                    "end": {"line": 2, "offset": 1},
                    "newText": ""
                }]},
                {"fileName": target, "textChanges": [{
                    "start": start, "end": start, "newText": SOURCE
                }]}
            ]
        }),
    );
}

fn assert_preview(work: &mut Workbench, fixture: &Fixture, path: &Path) {
    work.until("the Move to File preview opens", |work| {
        work.read(|view, _| {
            view.move_symbol().is_none()
                && view
                    .refactor
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.can_apply())
        })
    });
    let requests = execute(fixture);
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0]["params"]["arguments"][0], "getEditsForRefactor");
    assert_eq!(
        requests[0]["params"]["arguments"][1]["interactiveRefactorArguments"]["targetFile"],
        json!(path)
    );
}

#[gpui::test]
fn choosing_a_target_sends_its_canonical_path_and_opens_the_refactor_preview(
    cx: &mut TestAppContext,
) {
    run(cx, &[MOVE], |work, fixture, source| {
        let destination = work.write("geometry.ts", "export const point = 1;\n");
        reply_with_move(fixture, source, &destination, false);
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_preview(work, fixture, &destination);
        assert_eq!(
            fs::read_to_string(destination).unwrap(),
            "export const point = 1;\n"
        );
    });
}

#[gpui::test]
fn a_declared_name_conflict_is_shown_inline_and_sends_nothing(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, _| {
        work.write("geometry.ts", "export function area() { return 8; }\n");
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_message(work, "area is already declared in geometry.ts");
        assert!(execute(fixture).is_empty());
    });
}

#[gpui::test]
fn a_not_applicable_reason_is_shown_inline_and_the_chooser_stays_open(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, _| {
        work.write("geometry.ts", "export const point = 1;\n");
        let reason = "Cannot move statements to the selected file";
        data(
            fixture,
            "edits",
            json!({"edits": [], "notApplicableReason": reason}),
        );
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_message(work, reason);
        assert_eq!(execute(fixture).len(), 1);
    });
}

#[gpui::test]
fn empty_edits_are_reported_inline(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, _| {
        work.write("geometry.ts", "export const point = 1;\n");
        open_chooser(work);
        query(work, "geometry");
        work.keys("enter");
        assert_message(work, "TypeScript returned no changes for this move");
        assert_eq!(execute(fixture).len(), 1);
    });
}

#[gpui::test]
fn paths_are_project_relative_through_a_symlinked_root(cx: &mut TestAppContext) {
    let alias_dir = tempfile::tempdir().unwrap();
    let alias = alias_dir.path().join("alias");
    run(cx, &[MOVE], |work, fixture, source| {
        std::os::unix::fs::symlink(&work.root, &alias).unwrap();
        fs::create_dir(work.root.join("src")).unwrap();
        let destination = work.write("src/geometry.ts", "export const point = 1;\n");
        reply_with_move(fixture, source, &destination, false);
        work.update(|view, window, cx| {
            view.open_project(alias.clone(), cx);
            view.open_document(alias.join("shapes.ts"), cx);
            view.focus_editor(window, cx);
        });
        wait_for_source(work, source);
        let caret = SOURCE.find("area").unwrap();
        work.update(|view, _, cx| view.select_at(caret, false, false, cx));
        work.read(|view, _| {
            assert_eq!(view.project_root.as_deref(), Some(alias.as_path()));
            assert_eq!(
                view.documents.active().unwrap().key().unwrap().path(),
                source
            );
        });
        open_chooser(work);
        assert_eq!(rows(work), [move_symbol::NEW_FILE, "src/geometry.ts"]);
        work.keys("down enter");
        assert_preview(work, fixture, &destination);
    });
}

#[gpui::test]
fn the_new_file_row_prefills_a_path_and_validates_it_inline(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, source| {
        open_chooser(work);
        work.keys("enter");
        work.read(|view, _| {
            assert!(view.move_symbol().unwrap().path_mode);
            assert_eq!(view.line_input.as_ref().unwrap().text(), "area.ts");
        });
        work.keys("cmd-a");
        work.visual.simulate_input("missing/area.ts");
        work.keys("enter");
        assert_message(work, "The destination folder does not exist");
        assert!(execute(fixture).is_empty());
        work.keys("cmd-a");
        work.visual.simulate_input("area.ts");
        let destination = work.root.join("area.ts");
        reply_with_move(fixture, source, &destination, true);
        work.keys("enter");
        assert_preview(work, fixture, &destination);
        assert!(!destination.exists());
    });
}

#[gpui::test]
fn the_new_path_field_takes_telex_input(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, _| {
        open_chooser(work);
        work.keys("enter cmd-a");
        work.mark("tiế");
        assert_painted_mark(work, 0..3);
        work.keys("tab");
        assert!(work.read(|view, _| has_mark(view)));
        work.keys("escape");
        work.read(|view, _| {
            assert!(!has_mark(view));
            assert!(view.move_symbol().unwrap().path_mode);
        });
        work.mark("tiếng");
        work.keys("enter");
        work.read(|view, _| {
            let session = view.move_symbol().unwrap();
            assert!(session.path_mode && session.message.is_none());
            assert!(!has_mark(view));
            assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        });
        assert!(execute(fixture).is_empty());
        work.keys("escape");
        ready(work);
        assert!(!work.read(|view, _| view.move_symbol().unwrap().path_mode));
        work.keys("escape");
        assert!(work.read(|view, _| view.move_symbol().is_none()));
    });
}

#[gpui::test]
fn the_new_path_field_refuses_each_conflict_inline_and_sends_nothing(cx: &mut TestAppContext) {
    run(cx, &[MOVE], |work, fixture, _| {
        work.write("geometry.ts", "export const point = 1;\n");
        open_chooser(work);
        work.keys("enter");
        for (value, message) in [
            ("", "Enter a destination file path"),
            (
                "notes.md",
                "Choose a compatible TypeScript or JavaScript extension",
            ),
            ("shapes.ts", move_symbol::SAME_FILE),
            (
                "geometry.ts",
                "A file or folder already exists at that path",
            ),
            ("../outside.ts", "Choose a path inside the project"),
        ] {
            work.keys("cmd-a backspace");
            if !value.is_empty() {
                work.visual.simulate_input(value);
            }
            work.keys("enter");
            assert_message(work, message);
            assert!(work.read(|view, _| view.move_symbol().unwrap().path_mode));
        }
        assert!(execute(fixture).is_empty());
        assert!(!work.root.join("notes.md").exists());
    });
}

fn applied(work: &mut Workbench) {
    work.until("the move was applied", |work| {
        work.read(|view, _| view.refactor.preview.is_none() && !view.file_operation)
    });
}

#[gpui::test]
fn applying_a_move_to_a_new_file_then_undo_removes_it_and_redo_restores_it(
    cx: &mut TestAppContext,
) {
    run(cx, &[MOVE], |work, fixture, source| {
        let id = work.read(|view, _| view.documents.active.unwrap());
        open_chooser(work);
        work.keys("enter");
        let destination = work.root.join("area.ts");
        reply_with_move(fixture, source, &destination, true);
        work.keys("enter");
        assert_preview(work, fixture, &destination);
        work.click("refactor-preview-apply");
        applied(work);
        assert_eq!(work.text(id), "");
        assert_eq!(fs::read_to_string(&destination).unwrap(), SOURCE);
        work.update(|view, window, cx| view.focus_editor(window, cx));
        work.keys("cmd-z");
        work.settle();
        assert_eq!(work.text(id), SOURCE);
        assert!(!destination.exists(), "undo left the created file behind");
        work.keys("shift-cmd-z");
        work.settle();
        assert_eq!(work.text(id), "");
        assert_eq!(fs::read_to_string(&destination).unwrap(), SOURCE);
    });
}

#[gpui::test]
fn move_symbol_is_disabled_in_the_native_menu_at_a_local_name(cx: &mut TestAppContext) {
    let clock = cx.executor().clone();
    run_at(cx, &[MOVE], NESTED, "local", |work, _, _| {
        work.until("automatic actions populate the native menu mask", |work| {
            clock.advance_clock(Duration::from_millis(250));
            work.read(|view, _| view.action_context().refactor_families.is_some())
        });
        assert!(
            !work.read(|view, _| view.action_context().refactor_families.unwrap()
                & crate::state::refactor_menu::Family::Move.bit()
                != 0)
        );
    });
}

#[gpui::test]
fn move_symbol_can_target_a_barrel_that_reexports_the_source(cx: &mut TestAppContext) {
    run_at(
        cx,
        &[MOVE],
        "export function area() { return 6; }\nexport const keep = 1;\n",
        "area",
        |work, fixture, source| {
            let destination = work.write("geometry.ts", "export * from './barrel.js';\n");
            work.write("barrel.ts", "export * from './shapes.js';\n");
            reply_with_move(fixture, source, &destination, false);
            open_chooser(work);
            query(work, "geometry");
            work.keys("enter");
            work.until("destination check settles", |work| {
                work.read(|view, _| {
                    view.move_symbol().is_none()
                        || view
                            .move_symbol()
                            .is_some_and(|session| session.message.is_some())
                })
            });
            assert!(
                !execute(fixture).is_empty(),
                "source re-export blocked the move"
            );
            assert_preview(work, fixture, &destination);
        },
    );
}
