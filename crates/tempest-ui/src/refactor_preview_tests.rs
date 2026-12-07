use crate::{
    foundation::Foundation,
    refactor::{ExtractRename, Origin},
    refactor_preview::RefactorPreview,
    refactor_test_support::{Workbench, edit_file, held_script, uri, with_server},
    state::{
        actions::ActionId,
        dock::{Side, ToolWindowId},
        focus::FocusRegion,
        refactor::{Application, Conflict, EditPlan, Row, Sources, resolve_bytes},
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{ScrollStrategy, TestAppContext};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempest_lsp::code_action::EditSource;
use tempest_lsp::sync::Position;
use tempest_project::DocumentKey;
use tempest_text::{Change, EditCommand, EditKind};

fn fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let work = Workbench::new(temp.path(), cx);
    (temp, work)
}

fn open_preview(work: &mut Workbench, plan: EditPlan, title: &str) {
    work.update(|view, _, cx| {
        let mut origin = Origin::new(title);
        origin.preview = true;
        view.start_refactor(plan, origin, cx);
    });
    work.until("preview was not drawn", |work| {
        work.read(|view, _| view.dock.showing(ToolWindowId::RefactorPreview))
    });
}

fn plan(work: &Workbench, edits: Vec<Value>) -> EditPlan {
    work.plan(json!({"documentChanges": edits}))
}

fn panel(view: &Foundation) -> &RefactorPreview {
    view.refactor.preview.as_ref().unwrap()
}

fn applied(work: &mut Workbench) {
    work.until("apply did not finish", |work| {
        work.read(|view, _| view.refactor.preview.is_none() && !view.file_operation)
    });
}

#[gpui::test]
fn a_long_preview_row_fits_the_list_column(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(&format!("{}.ts", "long_file_name_".repeat(12)), "old");
    let replacement = "long_replacement_".repeat(12);
    let plan = plan(&work, vec![edit_file(&path, 3, &replacement, None)]);
    open_preview(&mut work, plan, "Rename");

    let list_right = work.bounds("refactor-preview-rows").unwrap().right();
    let mut overflowing = Vec::new();
    for row in ["refactor-preview-row-0", "refactor-preview-row-1"] {
        let row_right = work.bounds(row).unwrap().right();
        if row_right > list_right {
            overflowing.push(format!(
                "{row} ends at {row_right:?}, list at {list_right:?}"
            ));
        }
    }
    assert!(overflowing.is_empty(), "\n{}", overflowing.join("\n"));
}

#[gpui::test]
fn mouse_excludes_only_the_checked_edit(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("open.ts", "red blue\n");
    let id = work.open(&path);
    let mut edit = edit_file(&path, 3, "new", None);
    edit["edits"].as_array_mut().unwrap().push(json!({
        "range": {"start":{"line":0,"character":4}, "end":{"line":0,"character":8}},
        "newText":"cyan",
    }));
    let plan = plan(&work, vec![edit]);
    open_preview(&mut work, plan, "Change colours");

    assert!(work.bounds("dock-tab-refactor-preview").is_some());
    assert!(work.bounds("commit-preview-line-1").is_some());
    work.click("refactor-preview-check-1");
    work.read(|view, _| {
        let model = panel(view).model.borrow();
        assert_eq!(
            model.included(Row::Edit { file: 0, change: 0 }),
            Some(false)
        );
        assert_eq!(model.included(Row::Edit { file: 0, change: 1 }), Some(true));
        assert!(model.file_has_exclusions(0));
    });
    work.keys("cmd-enter");
    applied(&mut work);
    assert_eq!(work.text(id), "red cyan\n");
    assert_eq!(fs::read(path).unwrap(), b"red cyan\n");
}

#[gpui::test]
fn keyboard_collapses_files_and_excludes_a_whole_file(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let a = work.write("one.ts", "old");
    let b = work.write("two.ts", "old");
    let plan = plan(
        &work,
        vec![edit_file(&a, 3, "new", None), edit_file(&b, 3, "new", None)],
    );
    open_preview(&mut work, plan, "Rename");
    work.keys("left");
    assert_eq!(work.read(|view, _| panel(view).rows.len()), 3);
    work.keys("right");
    assert_eq!(work.read(|view, _| panel(view).rows.len()), 4);
    work.keys("left down space");
    work.read(|view, _| {
        assert_eq!(panel(view).selected_row(), Some(Row::File(1)));
        assert_eq!(
            panel(view).model.borrow().included(Row::File(1)),
            Some(false)
        );
    });
    work.click("refactor-preview-apply");
    applied(&mut work);
    assert_eq!(fs::read(a).unwrap(), b"new");
    assert_eq!(fs::read(b).unwrap(), b"old");
}

#[gpui::test]
fn file_operation_rows_have_no_checkbox(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.root.join("new.ts");
    let plan = plan(&work, vec![json!({"kind":"create", "uri":uri(&path)})]);
    open_preview(&mut work, plan, "Create a module");
    assert!(work.bounds("refactor-preview-row-0").is_some());
    assert!(work.bounds("refactor-preview-check-0").is_none());
    work.keys("space cmd-enter");
    applied(&mut work);
    assert_eq!(fs::read(path).unwrap(), b"");
}

#[gpui::test]
fn conflicts_appear_first_and_block_apply(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("open.ts", "old");
    let id = work.open(&path);
    let mut plan = plan(&work, vec![edit_file(&path, 3, "new", None)]);
    for (blocking, reason) in [(true, "Name already exists"), (false, "Review change")] {
        plan.conflicts.push(Conflict {
            blocking,
            reason: reason.into(),
            path: path.clone(),
        });
    }
    open_preview(&mut work, plan, "Rename");
    work.read(|view, _| {
        let panel = panel(view);
        let model = panel.model.borrow();
        assert_eq!(
            panel
                .rows
                .iter()
                .map(|i| model.row(*i).unwrap())
                .collect::<Vec<_>>(),
            [
                Row::Conflict(0),
                Row::Conflict(1),
                Row::File(0),
                Row::Edit { file: 0, change: 0 }
            ]
        );
        assert!(!panel.can_apply());
    });
    assert!(
        work.bounds("refactor-preview-row-0").unwrap().top()
            < work.bounds("refactor-preview-row-2").unwrap().top()
    );
    work.click("refactor-preview-apply");
    work.keys("cmd-enter");
    assert_eq!(work.text(id), "old");
    assert_eq!(fs::read(path).unwrap(), b"old");
    assert!(work.read(|view, _| view.refactor.preview.is_some()));
}

#[gpui::test]
fn annotations_open_preview_with_their_entries_checked(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("open.ts", "old");
    let plan = work.plan(json!({
        "documentChanges": [edit_file(&path, 3, "new", Some("confirm"))],
        "changeAnnotations": {"confirm": {"label":"Generated code", "needsConfirmation":true}}
    }));
    work.apply(plan, "Review generated code");
    work.until("confirmation did not open the preview", |work| {
        work.read(|view, _| view.dock.showing(ToolWindowId::RefactorPreview))
    });
    work.read(|view, _| {
        assert_eq!(panel(view).selected_row(), Some(Row::Conflict(0)));
        assert_eq!(
            panel(view)
                .model
                .borrow()
                .included(Row::Edit { file: 0, change: 0 }),
            Some(true)
        );
    });
    assert_eq!(fs::read(&path).unwrap(), b"old");
    work.click("refactor-preview-apply");
    applied(&mut work);
    assert_eq!(fs::read(path).unwrap(), b"new");
}

#[gpui::test]
fn stale_open_file_requires_refresh_and_validation_writes_nothing(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("open.ts", "old");
    let disk = work.write("other.ts", "old");
    let id = work.open(&path);
    let plan = plan(
        &work,
        vec![
            edit_file(&path, 3, "new", None),
            edit_file(&disk, 3, "new", None),
        ],
    );
    open_preview(&mut work, plan, "Rename");
    work.read(|view, _| {
        let candidate = panel(view).model.borrow().plan();
        Application::validate(&candidate, &view.documents).unwrap();
        Application::validate_disk(&candidate).unwrap();
    });
    assert_eq!(work.text(id), "old");
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(fs::read(&disk).unwrap(), b"old");
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.focus.owns(FocusRegion::Editor));
        assert!(view.refactor.preview.is_some());
    });
    work.update(|view, _, cx| view.edit(EditCommand::Insert("local "), EditKind::Isolated, cx));
    work.settle();
    assert!(work.bounds("refactor-preview-stale").is_some());
    work.click("refactor-preview-apply");
    assert_eq!(work.text(id), "local old");
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(fs::read(&disk).unwrap(), b"old");
    work.click("refactor-preview-refresh");
    work.until("refresh did not finish", |work| {
        work.read(|view, _| !panel(view).working)
    });
    assert!(work.read(|view, _| {
        panel(view)
            .stale
            .as_deref()
            .unwrap()
            .contains("fresh edits")
    }));
    work.keys("escape cmd-z");
    assert_eq!(work.text(id), "old");
    work.click("refactor-preview-refresh");
    work.until("refresh did not rebuild the unchanged baseline", |work| {
        work.read(|view, _| panel(view).can_apply())
    });
    assert_eq!(work.text(id), "old");
    assert_eq!(fs::read(&disk).unwrap(), b"old");
    work.keys("cmd-enter");
    applied(&mut work);
    assert_eq!(work.text(id), "new");
    assert_eq!(fs::read(&disk).unwrap(), b"new");
}

#[gpui::test]
fn dock_hide_cancels_held_apply_and_escape_only_returns_focus(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let path = work.write("source.ts", "old");
        let id = work.open(&path);
        fs::write(
            fixture.log.with_extension("jsonl.edit"),
            json!({
                "documentChanges":[edit_file(&path, 3, "new", None)]
            })
            .to_string(),
        )
        .unwrap();
        work.command();
        work.until("held preview did not open", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        work.keys("escape");
        assert!(
            work.read(|view, _| view.focus.owns(FocusRegion::Editor)
                && view.dock.visible_on(Side::Bottom))
        );
        assert!(
            !fixture
                .messages()
                .iter()
                .any(|frame| frame["id"] == "apply")
        );
        work.click("dock-hide");
        assert_eq!(
            work.apply_response(fixture),
            json!({"applied":false, "failureReason":"cancelled"})
        );
        assert!(work.bounds("dock-tab-refactor-preview").is_none());
        assert_eq!(work.text(id), "old");
        assert_eq!(fs::read(path).unwrap(), b"old");
    });
}

#[gpui::test]
fn a_second_refactoring_replaces_the_preview_and_cancels_the_held_reply(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let path = work.write("source.ts", "old");
        let next = work.write("next.ts", "old");
        let id = work.open(&path);
        fs::write(
            fixture.log.with_extension("jsonl.edit"),
            json!({
                "documentChanges":[edit_file(&path, 3, "first", None)]
            })
            .to_string(),
        )
        .unwrap();
        work.command();
        work.until("held preview did not open", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        let plan = plan(work, vec![edit_file(&next, 3, "second", None)]);
        open_preview(work, plan, "Second refactoring");
        assert_eq!(
            work.apply_response(fixture),
            json!({"applied":false, "failureReason":"cancelled"})
        );
        work.read(|view, _| {
            assert_eq!(
                panel(view).model.borrow().baseline().label,
                "Second refactoring"
            );
            assert!(
                ActionId::RefactorPreview
                    .spec()
                    .enabled(&view.action_context(), true)
            );
        });
        work.keys("cmd-enter");
        applied(work);
        assert_eq!(work.text(id), "old");
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(fs::read(next).unwrap(), b"second");
    });
}

#[gpui::test]
fn closing_the_preview_keeps_its_side_and_activates_another_tab(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("source.ts", "old");
    work.open(&path);
    let mut failures = Vec::new();
    for close in [
        "Cancel",
        "cmd-.",
        "focused toggle",
        "dock Hide",
        "cmd-enter",
    ] {
        work.update(|view, window, cx| {
            view.show_tool_window(ToolWindowId::Problems, window, cx);
            view.focus_editor(window, cx);
        });
        let plan = plan(&work, vec![edit_file(&path, 3, "new", None)]);
        open_preview(&mut work, plan, "Rename");
        assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
        match close {
            "Cancel" => work.click("refactor-preview-cancel"),
            "cmd-." => work.keys("cmd-."),
            "focused toggle" => work.update(|view, window, cx| {
                view.toggle_tool_window(ToolWindowId::RefactorPreview, window, cx);
            }),
            "dock Hide" => work.click("dock-hide"),
            "cmd-enter" => {
                work.keys("cmd-enter");
                applied(&mut work);
            }
            _ => unreachable!(),
        }
        work.settle();
        let (bottom_visible, problems_showing, preview_closed) = work.read(|view, _| {
            (
                view.dock.visible_on(Side::Bottom),
                view.dock.showing(ToolWindowId::Problems),
                view.refactor.preview.is_none(),
            )
        });
        let preview_tab_gone = work.bounds("dock-tab-refactor-preview").is_none();
        if !(bottom_visible && problems_showing && preview_closed && preview_tab_gone) {
            failures.push(format!(
                "{close}: bottom_visible={bottom_visible} problems_showing={problems_showing} preview_closed={preview_closed} preview_tab_gone={preview_tab_gone}",
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[gpui::test]
fn command_period_cancels_the_preview(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write("source.ts", "old");
    let plan = plan(&work, vec![edit_file(&path, 3, "new", None)]);
    open_preview(&mut work, plan, "Rename");
    work.keys("cmd-.");
    assert!(work.read(|view, _| view.refactor.preview.is_none() && view.focus.owns(FocusRegion::Editor)));
    assert_eq!(fs::read(path).unwrap(), b"old");
}

fn open_rename_preview(work: &mut Workbench) {
    let path = work.write("source.ts", "old");
    let plan = plan(work, vec![edit_file(&path, 3, "new", None)]);
    open_preview(work, plan, "Rename");
}

#[gpui::test]
fn cancel_hides_the_bottom_side_opened_by_the_preview(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    assert!(!work.read(|view, _| view.dock.visible_on(Side::Bottom)));
    open_rename_preview(&mut work);
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(!view.dock.visible_on(Side::Bottom));
        assert!(!view.dock.showing(ToolWindowId::RefactorPreview));
        assert_ne!(
            view.dock.active_on(Side::Bottom),
            Some(ToolWindowId::RefactorPreview)
        );
        assert!(view.focus.owns(FocusRegion::Editor));
    });
}

#[gpui::test]
fn replacing_a_hidden_preview_restores_the_hidden_dock(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Problems, window, cx);
    });
    work.settle();
    open_rename_preview(&mut work);
    work.visual
        .dispatch_action(crate::actions::HideAllToolWindows);
    work.settle();
    work.read(|view, _| {
        assert!(view.refactor.preview.is_some());
        assert!(!view.dock.visible_on(Side::Bottom));
    });

    let path = work.write("second.ts", "old");
    let plan = plan(&work, vec![edit_file(&path, 3, "new", None)]);
    open_preview(&mut work, plan, "Second rename");
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(!view.dock.visible_on(Side::Bottom));
        assert!(view.focus.owns(FocusRegion::Editor));
    });
}

#[gpui::test]
fn replacing_a_visible_preview_preserves_its_temporary_dock_open(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    assert!(!work.read(|view, _| view.dock.visible_on(Side::Bottom)));
    open_rename_preview(&mut work);

    let path = work.write("second.ts", "old");
    let plan = plan(&work, vec![edit_file(&path, 3, "new", None)]);
    open_preview(&mut work, plan, "Second rename");
    work.click("refactor-preview-cancel");
    assert!(!work.read(|view, _| view.dock.visible_on(Side::Bottom)));
}

#[gpui::test]
fn switching_to_problems_and_back_keeps_the_bottom_side_open(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    open_rename_preview(&mut work);
    work.click("dock-tab-problems");
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::Problems)));
    work.click("dock-tab-refactor-preview");
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Problems));
        assert!(view.focus.owns(FocusRegion::Editor));
    });
}

#[gpui::test]
fn cancelling_a_preview_moved_to_the_right_shows_its_first_tab(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    assert!(!work.read(|view, _| view.dock.visible_on(Side::Right)));
    open_rename_preview(&mut work);
    work.update(|view, window, cx| {
        view.move_tool_window(ToolWindowId::RefactorPreview, Side::Right, window, cx);
    });
    work.settle();
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::NpmScripts));
        assert!(view.focus.owns(FocusRegion::Editor));
    });
}

#[gpui::test]
fn cancelling_the_preview_keeps_an_already_maximized_bottom_side(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Problems, window, cx);
    });
    work.settle();
    work.click("dock-maximize");
    assert!(work.read(|view, _| view.dock.maximized()));
    open_rename_preview(&mut work);
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(view.dock.maximized());
        assert!(view.dock.showing(ToolWindowId::Problems));
        assert!(view.tool_window_focused(ToolWindowId::Problems));
    });
}

#[gpui::test]
fn closing_a_maximized_preview_protects_the_hidden_document(cx: &mut TestAppContext) {
    let mut edits = Vec::new();
    for maximize_before_preview in [true, false] {
        for apply in [false, true] {
            let (_temp, mut work) = fixture(cx);
            let source = work.write("source.ts", "old");
            let id = work.open(&source);
            let target = work.write("target.ts", "old");
            let plan = plan(&work, vec![edit_file(&target, 3, "new", None)]);
            let successor = if maximize_before_preview {
                work.update(|view, window, cx| {
                    view.show_tool_window(ToolWindowId::Problems, window, cx);
                });
                work.settle();
                work.click("dock-maximize");
                open_preview(&mut work, plan, "Rename");
                ToolWindowId::Problems
            } else {
                assert!(!work.read(|view, _| view.dock.visible_on(Side::Bottom)));
                open_preview(&mut work, plan, "Rename");
                work.click("dock-maximize");
                ToolWindowId::Terminal
            };
            if apply {
                work.keys("cmd-enter");
                applied(&mut work);
                assert_eq!(fs::read(&target).unwrap(), b"new");
            } else {
                work.click("refactor-preview-cancel");
                assert_eq!(fs::read(&target).unwrap(), b"old");
            }
            assert!(work.bounds("editor-column").is_none());
            work.read(|view, _| {
                assert!(view.refactor.preview.is_none());
                assert!(view.dock.maximized());
                assert!(view.dock.showing(successor));
            });
            assert_eq!(work.text(id), "old");
            work.keys("delete");
            let after_delete = work.text(id);
            work.keys("cmd-a cmd-x");
            let after_cut = work.text(id);
            let successor_focused = work.read(|view, _| view.tool_window_focused(successor));
            if after_delete != "old" || after_cut != "old" || !successor_focused {
                edits.push((successor, apply, after_delete, after_cut, successor_focused));
            }
        }
    }
    assert!(
        edits.is_empty(),
        "(successor, apply, after delete, after cut, focused): {edits:?}"
    );
}

#[gpui::test]
fn applying_an_extraction_keeps_the_maximized_dock_focused(cx: &mut TestAppContext) {
    let mut failures = Vec::new();
    for frame_before_continuation in [true, false] {
        let mut cx = cx.new_app();
        with_server(&mut cx, "", |work, server| {
            let script = fs::read_to_string(&server.server).unwrap().replace(
                "capabilities=dict(executeCommandProvider=",
                "capabilities=dict(renameProvider=True, executeCommandProvider=",
            );
            fs::write(&server.server, script).unwrap();
            let source = work.write("source.ts", "old");
            let id = work.open(&source);
            work.until("rename capability did not arrive", |work| {
                work.read(|view, _| view.rename_target().is_some())
            });
            let extracted = work.root.join("extracted.ts");
            let plan = plan(
                work,
                vec![
                    edit_file(&source, 3, "extracted()", None),
                    json!({"kind": "create", "uri": uri(&extracted)}),
                    edit_file(&extracted, 0, "export function extracted() {}", None),
                ],
            );
            work.update(|view, _, cx| {
                let mut origin = Origin::new("Extract to new file");
                origin.preview = true;
                origin.continuation = Some(
                    ExtractRename::new(
                        view.rename_target().unwrap(),
                        Position {
                            line: 0,
                            character: 0,
                        },
                        &plan,
                    )
                    .unwrap(),
                );
                view.start_refactor(plan, origin, cx);
            });
            work.until("preview was not drawn", |work| {
                work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview))
            });
            work.click("dock-maximize");
            assert!(work.bounds("editor-column").is_none());
            work.update(|view, _, _| {
                // GPUI normally draws at the end of each test update.
                view.refactor.defer_preview_dock_close = !frame_before_continuation;
            });
            work.keys("cmd-enter");
            applied(work);
            assert_eq!(work.text(id), "extracted()");
            assert_eq!(
                fs::read_to_string(&extracted).unwrap(),
                "export function extracted() {}"
            );
            assert_eq!(
                work.read(|view, _| view.dock.showing(ToolWindowId::RefactorPreview)),
                !frame_before_continuation,
            );
            if !frame_before_continuation {
                work.update(|view, _, cx| {
                    view.refactor.defer_preview_dock_close = false;
                    cx.notify();
                });
            }
            assert!(work.bounds("editor-column").is_none());
            work.read(|view, _| {
                assert!(view.dock.maximized());
                assert!(view.dock.showing(ToolWindowId::Terminal));
                if !view.tool_window_focused(ToolWindowId::Terminal) {
                    failures.push((
                        frame_before_continuation,
                        view.focus.owns(FocusRegion::Editor),
                    ));
                }
            });
        });
    }
    assert!(
        failures.is_empty(),
        "Terminal lost focus (frame first, Editor focused): {failures:?}"
    );
}

#[gpui::test]
fn cancelling_the_only_tab_hides_its_side(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.update(|view, window, cx| {
        view.move_tool_window(ToolWindowId::NpmScripts, Side::Left, window, cx);
        view.move_tool_window(ToolWindowId::Coverage, Side::Left, window, cx);
        view.move_tool_window(ToolWindowId::AgentChat, Side::Left, window, cx);
    });
    open_rename_preview(&mut work);
    work.update(|view, window, cx| {
        view.move_tool_window(ToolWindowId::RefactorPreview, Side::Right, window, cx);
    });
    work.settle();
    assert!(work.read(|view, _| view.tool_window_focused(ToolWindowId::RefactorPreview)));
    work.click("refactor-preview-cancel");
    work.read(|view, _| {
        assert!(!view.dock.visible_on(Side::Right));
        assert_eq!(view.dock.active_on(Side::Right), None);
        assert!(view.focus.owns(FocusRegion::Editor));
    });
}

#[gpui::test]
fn ten_thousand_edits_paint_only_visible_rows(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let mut plan = EditPlan::empty("Rename", EditSource::Inline, &work.root).unwrap();
    for file in 0..100 {
        let path = work.write(&format!("file-{file}.ts"), "a ".repeat(100));
        let key = DocumentKey::new(&path).unwrap();
        let changes = (0..100)
            .map(|i| Change::new(i * 2..i * 2 + 1, "b"))
            .collect();
        plan.files.extend(
            resolve_bytes(&key, None, changes, &Sources::default(), &work.root)
                .unwrap()
                .files,
        );
    }
    open_preview(&mut work, plan, "Rename");
    let list = work.bounds("refactor-preview-rows").unwrap();
    let row = work.bounds("refactor-preview-row-0").unwrap();
    let visible = (f32::from(list.size.height) / f32::from(row.size.height)).ceil() as usize;
    work.read(|view, _| {
        let panel = panel(view);
        assert_eq!(panel.rows.len(), 10_100);
        let model = panel.model.borrow();
        assert!(model.diff_cached(0));
        assert!(!model.diff_cached(99));
        let painted = panel.painted.borrow();
        assert!(painted.contains(&0));
        assert!(!painted.contains(&10_099));
        assert!(
            painted.len() <= visible + 2,
            "painted {} rows",
            painted.len()
        );
    });
    work.update(|view, _, cx| {
        let panel = view.refactor.preview.as_mut().unwrap();
        panel.select(panel.rows.len() - 1);
        panel
            .list_scroll
            .scroll_to_item(panel.cursor, ScrollStrategy::Nearest);
        cx.notify();
    });
    work.settle();
    work.read(|view, _| {
        let panel = panel(view);
        assert!(panel.model.borrow().diff_cached(99));
        let painted = panel.painted.borrow();
        assert!(painted.contains(&10_099));
        assert!(
            painted.len() <= (visible + 2) * 2,
            "painted {} rows",
            painted.len()
        );
    });
}

#[gpui::test]
fn all_three_preview_scenes_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (name, kind) in [
            ("refactor-preview", RefactorScene::Preview),
            (
                "refactor-preview-conflicts",
                RefactorScene::PreviewConflicts,
            ),
            ("refactor-preview-stale", RefactorScene::PreviewStale),
        ] {
            assert!(find(name).unwrap().steps.contains(&Step::Refactor(kind)));
            work.update(|view, window, cx| view.arrange_refactor_scene(kind, window, cx));
            work.until(name, |work| {
                work.read(|view, _| view.refactor_scene_ready(kind))
            });
            assert!(work.bounds("refactor-preview").is_some());
            match kind {
                RefactorScene::Preview => {
                    work.read(|view, _| {
                        let panel = panel(view);
                        assert_eq!(panel.model.borrow().baseline().files.len(), 3);
                        assert!(panel.collapsed[1]);
                        assert_eq!(
                            panel
                                .model
                                .borrow()
                                .included(Row::Edit { file: 0, change: 1 }),
                            Some(false)
                        );
                    });
                    assert!(work.bounds("commit-preview-line-1").is_some());
                }
                RefactorScene::PreviewConflicts => {
                    assert_eq!(
                        work.read(|view, _| panel(view).selected_row()),
                        Some(Row::Conflict(0))
                    );
                }
                RefactorScene::PreviewStale => {
                    assert!(work.bounds("refactor-preview-refresh").is_some());
                }
                _ => unreachable!(),
            }
        }
    }
}
