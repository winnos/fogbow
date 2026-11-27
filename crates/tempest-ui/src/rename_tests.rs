use super::{NameKind, UNAVAILABLE, quoted_range};
use crate::{
    refactor_test_support::{Workbench, uri, with_server},
    state::{
        actions::ActionId,
        documents::DocumentId,
        focus::FocusRegion,
        intention_bulb::Bulb,
        lsp::tests::Fixture,
        refactor_scenes::RefactorScene,
        scenes::{Step, find, names},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{EntityInputHandler, TestAppContext};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempest_text::{Buffer, EditCommand, EditKind, SelectionSet};

const BASE: &str = "let old = old;\n";
const EDITED: &str = "let name = name;\n";
const RENAME: &str = "textDocument/rename";
const PREPARE: &str = "textDocument/prepareRename";
const CHANGE: &str = "textDocument/didChange";
const SCRIPT: &str = r#"
    if method in ('textDocument/didOpen', 'textDocument/didChange'):
        last_document = message['params']['textDocument']
    if method == 'textDocument/didChange' and 'pending_rename' in globals():
        send(dict(id=pending_rename, result=pending_edit))
        del pending_rename
    if method == 'textDocument/prepareRename':
        if os.path.exists(log + '.refuse'):
            send(dict(id=message['id'], error=dict(code=-32602, message='This is a built-in symbol')))
        else:
            line = message['params']['position']['line']
            span = dict(start=dict(line=line, character=4), end=dict(line=line, character=7))
            send(dict(id=message['id'], result=dict(range=span, placeholder='old')))
    if method == 'textDocument/documentHighlight':
        line = message['params']['position']['line']
        starts = [4, 10]
        if os.path.exists(log + '.many'):
            starts += [15 + i * 5 for i in range(1000)]
        result = [dict(range=dict(start=dict(line=line, character=start),
                                  end=dict(line=line, character=start + 3)), kind=2)
                  for start in starts]
        send(dict(id=message['id'], result=result))
    if method == 'textDocument/rename':
        with open(log + '.rename-version', 'w') as destination:
            json.dump(last_document['version'], destination)
        if os.path.exists(log + '.delay'):
            pending_rename = message['id']
            with open(log + '.edit') as source:
                pending_edit = json.load(source)
        elif os.path.exists(log + '.error'):
            send(dict(id=message['id'], error=dict(code=-32602, message='Choose a different name')))
        else:
            with open(log + '.edit') as source:
                edit = json.load(source)
            for change in edit['documentChanges']:
                if change.get('textDocument', {}).get('uri') == last_document['uri']:
                    change['textDocument']['version'] = last_document['version']
            send(dict(id=message['id'], result=edit))
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[]))
"#;

fn run(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture, &Path, DocumentId)) {
    with_server(cx, SCRIPT, |work, fixture| {
        let source = fs::read_to_string(&fixture.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=",
            "capabilities=dict(renameProvider=dict(prepareProvider=True), documentHighlightProvider=True, codeActionProvider=True, executeCommandProvider=",
        );
        fs::write(&fixture.server, source).unwrap();
        let path = work.write("editor.ts", BASE);
        let id = work.open(&path);
        work.keys("right right right right right");
        work.until("rename action unavailable", |work| {
            work.read(|view, _| {
                ActionId::RenameSymbol
                    .spec()
                    .enabled(&view.action_context(), true)
                    && view
                        .lsp_versions
                        .iter()
                        .any(|((_, key), _)| key.path() == path)
            })
        });
        test(work, fixture, &path, id);
    });
}

fn edit(path: &Path, line: usize, positions: &[usize]) -> Value {
    let edits: Vec<_> = positions
        .iter()
        .map(|start| {
            json!({
                "range": { "start": { "line": line, "character": start },
                           "end": { "line": line, "character": start + 3 } },
                "newText": "name"
            })
        })
        .collect();
    json!({ "textDocument": { "uri": uri(path), "version": null }, "edits": edits })
}

fn response(fixture: &Fixture, changes: Vec<Value>) {
    fs::write(
        fixture.log.with_extension("jsonl.edit"),
        json!({ "documentChanges": changes }).to_string(),
    )
    .unwrap();
}

fn frames(fixture: &Fixture, methods: &[&str]) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|message| {
            message["method"]
                .as_str()
                .is_some_and(|method| methods.contains(&method))
        })
        .collect()
}

fn start(work: &mut Workbench, id: DocumentId) {
    work.keys("shift-f6");
    work.until("linked rename did not start", |work| {
        work.read(|view, _| view.rename.holds(id))
    });
}

fn type_text(work: &mut Workbench, text: &str) {
    work.update(|view, window, cx| view.replace_text_in_range(None, text, window, cx));
    work.settle();
}

fn flushed(work: &mut Workbench, fixture: &Fixture, count: usize) {
    work.until("didChange did not reach the server", |_| {
        frames(fixture, &[CHANGE]).len() >= count
    });
}

fn released(work: &mut Workbench, id: DocumentId) {
    work.until("the rename still holds the document", |work| {
        !work.read(|view, _| view.rename.holds(id))
    });
}

#[test]
fn prepared_name_context_accepts_unicode_private_and_quoted_names() {
    let binding = NameKind::prepared(&Buffer::new("old"), &(0..3), Path::new("editor.ts"));
    for name in ["tiếng", "$value", "_new2", "a\u{200c}b"] {
        assert!(binding.accepts(name), "{name}");
    }
    for name in ["while", "\u{200c}a", "🚀", "two words"] {
        assert!(!binding.accepts(name), "{name}");
    }

    let private = NameKind::prepared(&Buffer::new("#old"), &(0..4), Path::new("editor.ts"));
    assert!(private.accepts("#tiếng"));
    assert!(!private.accepts("tiếng"));

    let source = Buffer::new("\"old\"; obj.old;");
    let property = NameKind::prepared(&source, &(1..4), Path::new("editor.ts"));
    assert!(property.accepts("two words"));
    assert!(!property.accepts("two \"words\""));
    assert!(!quoted_range(&source, &(11..14)));
}

#[gpui::test]
fn invalid_binding_names_do_not_send_rename_requests(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        response(fixture, vec![edit(path, 0, &[4, 10])]);
        for (dialog, name) in [(false, "two words"), (true, "class"), (true, "2names")] {
            start(work, id);
            if dialog {
                work.keys("shift-f6");
            }
            type_text(work, name);
            work.keys("enter");
            work.read(|view, _| {
                assert!(
                    view.rename
                        .linked
                        .as_ref()
                        .is_some_and(|linked| linked.request.is_none()),
                    "an invalid binding name started a rename: {name}"
                );
            });
            assert!(frames(fixture, &[RENAME]).is_empty());
            assert_eq!(fs::read_to_string(path).unwrap(), BASE);
            work.keys("escape");
            assert_eq!(work.text(id), BASE);
        }
    });
}

#[gpui::test]
fn rename_rejects_unversioned_ranges_after_another_open_document_changes(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        let other = work.write("other.ts", BASE);
        let other_id = work.open(&other);
        work.open(path);
        work.until("other document was not acknowledged", |work| {
            work.read(|view, _| view.lsp_versions.keys().any(|(_, key)| key.path() == other))
        });
        fs::write(fixture.log.with_extension("jsonl.delay"), "").unwrap();
        let edits = edit(&other, 0, &[4, 10]);
        fs::write(
            fixture.log.with_extension("jsonl.edit"),
            json!({"changes": {uri(&other): edits["edits"]}}).to_string(),
        )
        .unwrap();
        start(work, id);
        type_text(work, "name");
        work.keys("enter");
        work.until("rename was not requested", |_| {
            !frames(fixture, &[RENAME]).is_empty()
        });
        work.update(|view, _, cx| {
            let doc = view.documents.get_mut(other_id).unwrap();
            let tx = tempest_text::Transaction::new(
                vec![tempest_text::Change::new(0..0, "prefix ")],
                doc.selections.clone(),
                SelectionSet::caret(0),
            );
            doc.apply(&tx, EditKind::Isolated, std::time::Duration::ZERO)
                .unwrap();
            view.sync_language_server(cx);
        });
        work.until("rename reply was not processed", |work| {
            work.read(|view, _| {
                !view.rename.holds(id) && view.rename.pending.is_none() && !view.file_operation
            })
        });
        assert_eq!(work.text(other_id), format!("prefix {BASE}"));
        assert_eq!(fs::read_to_string(&other).unwrap(), BASE);
        work.read(|view, _| {
            let (_, error) = view
                .rename
                .error
                .as_ref()
                .expect("expected stale edit rejection");
            assert!(error.contains("other.ts"), "{error}");
        });
    });
}

#[gpui::test]
fn rename_requests_the_original_position_and_synchronized_version(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        response(fixture, vec![edit(path, 0, &[4, 10])]);
        start(work, id);
        assert_eq!(
            work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .selections
                    .selections
                    .iter()
                    .map(|selection| selection.range())
                    .collect::<Vec<_>>()
            }),
            [4..7, 10..13]
        );
        type_text(work, "name");
        assert_eq!(work.text(id), EDITED);
        assert!(frames(fixture, &[CHANGE, RENAME]).is_empty());
        work.keys("enter");
        flushed(work, fixture, 1);
        released(work, id);
        let wire = frames(fixture, &[RENAME, CHANGE]);
        assert_eq!(wire.len(), 2, "{wire:?}");
        assert_eq!(wire[0]["method"], RENAME);
        assert_eq!(
            wire[0]["params"]["position"],
            json!({"line":0, "character":5})
        );
        assert_eq!(wire[0]["params"]["newName"], "name");
        assert_eq!(wire[1]["method"], CHANGE);
        let base =
            frames(fixture, &["textDocument/didOpen"])[0]["params"]["textDocument"]["version"]
                .clone();
        let requested: Value = serde_json::from_str(
            &fs::read_to_string(fixture.log.with_extension("jsonl.rename-version")).unwrap(),
        )
        .unwrap();
        assert_eq!(requested, base);
        assert!(
            wire[1]["params"]["contentChanges"]
                .as_array()
                .unwrap()
                .iter()
                .all(|change| change["text"] == "name")
        );
        assert_eq!(work.text(id), EDITED);
        work.keys("cmd-z");
        assert_eq!(work.text(id), BASE);
    });
}

#[gpui::test]
fn an_unsent_extract_edit_is_synced_before_linked_rename_starts(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        response(fixture, vec![edit(path, 1, &[4, 10])]);
        work.update(|view, _, cx| {
            view.documents.get_mut(id).unwrap().selections = SelectionSet::caret(0);
            view.edit(
                EditCommand::Insert("// extracted\n"),
                EditKind::Isolated,
                cx,
            );
            let doc = view.documents.get_mut(id).unwrap();
            let version = doc.history.version();
            assert!(!doc.lsp_edits.as_ref().unwrap().is_empty());
            view.begin_symbol_rename("// extracted\n".len() + 5, Some(version), cx);
            assert!(!view.rename.holds(id));
        });
        work.until("rename did not start after extract", |work| {
            work.read(|view, _| view.rename.holds(id))
        });
        type_text(work, "name");
        work.keys("enter");
        flushed(work, fixture, 2);
        let wire = frames(fixture, &[CHANGE, PREPARE, RENAME]);
        assert_eq!(
            wire.iter()
                .map(|message| message["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [CHANGE, PREPARE, RENAME, CHANGE]
        );
        assert_eq!(
            wire[2]["params"]["position"],
            json!({"line":1, "character":5})
        );
        let requested: Value = serde_json::from_str(
            &fs::read_to_string(fixture.log.with_extension("jsonl.rename-version")).unwrap(),
        )
        .unwrap();
        assert_eq!(requested, wire[0]["params"]["textDocument"]["version"]);
        assert_eq!(work.text(id), format!("// extracted\n{EDITED}"));
    });
}

#[gpui::test]
fn two_files_wait_for_preview_and_undo_as_one_workspace_entry(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        let other = work.write("other.ts", "old();\n");
        response(
            fixture,
            vec![edit(path, 0, &[4, 10]), edit(&other, 0, &[0])],
        );
        start(work, id);
        type_text(work, "name");
        work.keys("enter");
        released(work, id);
        work.until("rename did not open the Refactor Preview", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        assert_eq!(work.text(id), BASE);
        assert_eq!(fs::read_to_string(&other).unwrap(), "old();\n");
        assert!(frames(fixture, &[CHANGE]).is_empty());
        work.click("refactor-preview-apply");
        work.until("the two-file workspace change did not finish", |work| {
            work.read(|view, _| !view.file_operation && view.refactor.preview.is_none())
        });
        assert_eq!(work.text(id), EDITED);
        assert_eq!(fs::read_to_string(&other).unwrap(), "name();\n");
        work.update(|view, window, cx| view.focus_editor(window, cx));
        work.keys("cmd-z");
        work.until("the workspace undo did not finish", |work| {
            work.read(|view, _| !view.file_operation)
        });
        assert_eq!(work.text(id), BASE);
        assert_eq!(fs::read_to_string(&other).unwrap(), "old();\n");
    });
}

#[gpui::test]
fn escape_cancels_the_session_without_polluting_history_or_sync(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        start(work, id);
        type_text(work, "name");
        work.keys("escape");
        released(work, id);
        assert_eq!(work.text(id), BASE);
        assert!(frames(fixture, &[RENAME, CHANGE]).is_empty());
        work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            assert!(!doc.dirty && !doc.history.can_undo() && !doc.history.can_redo());
        });
        type_text(work, "X");
        flushed(work, fixture, 1);
        assert_eq!(
            frames(fixture, &[CHANGE])[0]["params"]["contentChanges"][0]["text"],
            "X"
        );
    });
}

#[gpui::test]
fn unchanged_name_releases_the_hold_without_renaming(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        start(work, id);
        type_text(work, "old");
        work.keys("enter");
        released(work, id);
        assert_eq!(work.text(id), BASE);
        assert!(frames(fixture, &[CHANGE, RENAME]).is_empty());
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn prepare_error_shows_the_server_message_at_the_caret(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        fs::write(fixture.log.with_extension("jsonl.refuse"), "").unwrap();
        work.keys("shift-f6");
        work.until("no rename error", |work| {
            work.read(|view, _| view.rename.error.is_some())
        });
        assert!(work.bounds("rename-unavailable").is_some());
        assert_eq!(
            work.read(|view, _| view.rename.error.as_ref().unwrap().1.clone()),
            "This is a built-in symbol"
        );
        assert!(!work.read(|view, _| view.rename.holds(id)));
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn server_rename_error_restores_and_releases_the_buffer(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        fs::write(fixture.log.with_extension("jsonl.error"), "").unwrap();
        start(work, id);
        type_text(work, "name");
        work.keys("enter");
        released(work, id);
        assert_eq!(work.text(id), BASE);
        assert_eq!(
            work.read(|view, _| view.rename.error.as_ref().unwrap().1.clone()),
            "Choose a different name"
        );
        assert!(frames(fixture, &[CHANGE]).is_empty());
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn second_shortcut_prefills_the_dialog_and_preview_accepts_a_single_file(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        response(fixture, vec![edit(path, 0, &[4, 10])]);
        start(work, id);
        type_text(work, "name");
        work.keys("shift-f6");
        assert!(work.bounds("rename-dialog").is_some());
        assert_eq!(
            work.read(|view, _| view.text_target().unwrap().text()),
            "name"
        );
        work.click("rename-button-Preview");
        work.until("the single-file preview did not open", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        assert_eq!(work.text(id), BASE);
    });
}

#[gpui::test]
fn a_blocking_edit_reaches_the_refactor_conflict_surface(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        response(
            fixture,
            vec![
                edit(path, 0, &[4, 10]),
                json!({"kind":"delete", "uri":uri(path)}),
            ],
        );
        start(work, id);
        type_text(work, "name");
        work.keys("enter");
        work.until("the conflict preview did not open", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        assert!(!work.read(|view, _| view.refactor.preview.as_ref().unwrap().can_apply()));
        assert_eq!(work.text(id), BASE);
        assert!(frames(fixture, &[CHANGE]).is_empty());
    });
}

#[gpui::test]
fn focus_loss_reverts_before_the_next_editor_change(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        start(work, id);
        type_text(work, "name");
        work.update(|view, window, cx| view.focus_region(FocusRegion::Tree, window, cx));
        assert_eq!(work.text(id), BASE);
        assert!(!work.read(|view, _| view.rename.holds(id)));
        work.update(|view, window, cx| view.focus_editor(window, cx));
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn closing_and_reopening_the_tab_releases_its_hold(cx: &mut TestAppContext) {
    run(cx, |work, fixture, path, id| {
        start(work, id);
        type_text(work, "name");
        work.keys("cmd-w");
        assert!(work.read(|view, _| view.documents.get(id).is_none()));
        let reopened = work.open(path);
        assert_eq!(work.text(reopened), BASE);
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn replacing_the_language_server_discards_provisional_text(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        start(work, id);
        type_text(work, "name");
        work.update(|view, _, cx| assert!(view.restart_language_server(cx)));
        released(work, id);
        assert_eq!(work.text(id), BASE);
        work.until("the new server did not attach", |_| {
            frames(fixture, &["textDocument/didOpen"]).len() >= 2
        });
        assert_eq!(
            frames(fixture, &["textDocument/didOpen"])[1]["params"]["textDocument"]["text"],
            BASE
        );
        type_text(work, "X");
        flushed(work, fixture, 1);
    });
}

#[gpui::test]
fn the_inline_lightbulb_hides_while_linked_rename_is_active(cx: &mut TestAppContext) {
    run(cx, |work, _, _, id| {
        work.update(|view, _, cx| {
            let version = view.documents.get(id).unwrap().version;
            view.seed_intention_bulb_scene(id, version, Bulb::Available);
            cx.notify();
        });
        work.settle();
        assert!(work.bounds("intention-bulb").is_some());
        start(work, id);
        assert!(work.bounds("intention-bulb").is_none());
        work.keys("escape");
        assert!(work.bounds("intention-bulb").is_some());
    });
}

#[gpui::test]
fn the_context_actions_rename_row_starts_linked_editing(cx: &mut TestAppContext) {
    run(cx, |work, _, _, id| {
        work.keys("alt-enter");
        work.until("rename row did not arrive", |work| {
            work.read(|view, _| {
                view.intentions
                    .as_ref()
                    .and_then(|popup| popup.list.selected())
                    .is_some_and(|entry| entry.title == "Rename Symbol…")
            })
        });
        work.keys("enter");
        work.until("the local action did not start rename", |work| {
            work.read(|view, _| view.rename.holds(id))
        });
    });
}

fn composing(cx: &mut TestAppContext, dialog: bool, key: &str) {
    run(cx, |work, fixture, _, id| {
        start(work, id);
        if dialog {
            work.keys("shift-f6");
        }
        work.mark("tiếng");
        assert!(work.read(|view, _| view.input_composition().is_some()));
        work.keys(key);
        work.read(|view, _| {
            assert!(view.rename.holds(id));
            assert_eq!(view.rename.dialog_open(), dialog);
            assert_eq!(view.input_composition().is_some(), key == "tab");
            if dialog {
                assert!(
                    view.text_target().is_some(),
                    "focus moved away from the name field"
                );
                let input = view.text_target().unwrap();
                assert_eq!(
                    input.buffer.to_string(),
                    if key == "enter" { "tiếng" } else { "old" }
                );
            } else {
                let (visible, _) = view.visible_snapshot().unwrap();
                assert_eq!(
                    visible.to_string(),
                    match key {
                        "escape" => BASE,
                        "tab" => "let tiếng = old;\n",
                        _ => "let tiếng = tiếng;\n",
                    }
                );
            }
        });
        assert!(frames(fixture, &[RENAME, CHANGE]).is_empty());
    });
}

#[gpui::test]
fn linked_enter_commits_only_the_mark_into_all_mirrors(cx: &mut TestAppContext) {
    composing(cx, false, "enter");
}

#[gpui::test]
fn linked_escape_clears_only_the_mark(cx: &mut TestAppContext) {
    composing(cx, false, "escape");
}

#[gpui::test]
fn linked_tab_preserves_the_mark(cx: &mut TestAppContext) {
    composing(cx, false, "tab");
}

#[gpui::test]
fn dialog_enter_commits_only_the_name_field_mark(cx: &mut TestAppContext) {
    composing(cx, true, "enter");
}

#[gpui::test]
fn dialog_escape_clears_only_the_name_field_mark(cx: &mut TestAppContext) {
    composing(cx, true, "escape");
}

#[gpui::test]
fn dialog_tab_preserves_the_mark_and_field_focus(cx: &mut TestAppContext) {
    composing(cx, true, "tab");
}

#[gpui::test]
fn rename_scenes_register_and_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let executor = cx.executor().clone();
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (name, scene) in [
            ("rename-in-place", RefactorScene::RenameInPlace),
            ("rename-in-place-telex", RefactorScene::RenameInPlaceTelex),
            ("rename-dialog", RefactorScene::RenameDialog),
            ("rename-dialog-telex", RefactorScene::RenameDialogTelex),
            ("rename-unavailable", RefactorScene::RenameUnavailable),
        ] {
            assert_eq!(
                names()
                    .into_iter()
                    .filter(|registered| *registered == name)
                    .count(),
                1
            );
            assert!(
                find(name)
                    .unwrap()
                    .steps
                    .iter()
                    .any(|step| matches!(step, Step::Refactor(kind) if *kind == scene))
            );
            let mut work = Workbench::new(&root, cx);
            work.update(|view, window, cx| {
                cx.set_global(ThemeAdapter::new(appearance));
                view.arrange_refactor_scene(scene, window, cx);
            });
            work.until(name, |work| {
                executor.advance_clock(std::time::Duration::from_millis(10));
                work.read(|view, _| view.refactor_scene_ready(scene))
            });
            if scene == RefactorScene::RenameUnavailable {
                assert!(work.bounds("rename-unavailable").is_some());
                assert_ne!(
                    work.read(|view, _| view.rename.error.as_ref().unwrap().1.clone()),
                    UNAVAILABLE
                );
            }
            if matches!(
                scene,
                RefactorScene::RenameDialog | RefactorScene::RenameDialogTelex
            ) {
                assert!(work.bounds("rename-name").is_some());
            }
        }
    }
}

#[gpui::test]
fn more_occurrences_than_editor_carets_opens_the_dialog(cx: &mut TestAppContext) {
    run(cx, |work, fixture, _, id| {
        fs::write(fixture.log.with_extension("jsonl.many"), "").unwrap();
        work.update(|view, _, cx| {
            view.documents.get_mut(id).unwrap().selections = SelectionSet::caret(BASE.len() - 1);
            view.edit(
                EditCommand::Insert(&" old;".repeat(SelectionSet::MAX)),
                EditKind::Isolated,
                cx,
            );
            view.documents.get_mut(id).unwrap().selections = SelectionSet::caret(5);
        });
        start(work, id);
        assert!(work.bounds("rename-dialog").is_some());
        assert_eq!(
            work.read(|view, _| view.text_target().unwrap().text()),
            "old"
        );
    });
}

#[test]
fn prepared_private_name_rejects_constructor() {
    let private = NameKind::prepared(
        &Buffer::new("class C { #old; }"),
        &(10..14),
        Path::new("editor.ts"),
    );
    assert!(!private.accepts("#constructor"));
}

#[test]
fn prepared_member_names_accept_reserved_words() {
    for text in [
        "obj.old",
        "obj?.old",
        "class C { old() {} }",
        "class C { old = 1; }",
        "const value = { old: 1 };",
        "const value = { old() {} };",
    ] {
        let start = text.find("old").unwrap();
        let member = NameKind::prepared(
            &Buffer::new(text),
            &(start..start + 3),
            Path::new("editor.ts"),
        );
        assert!(member.accepts("class"), "{text}");
        assert!(!member.accepts("two words"), "{text}");
    }
    for text in [
        "const old = 1;",
        "const value = { old };",
        "class C { method(old) {} }",
    ] {
        let start = text.find("old").unwrap();
        let binding = NameKind::prepared(
            &Buffer::new(text),
            &(start..start + 3),
            Path::new("editor.ts"),
        );
        assert!(!binding.accepts("class"), "{text}");
    }
}
