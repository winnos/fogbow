use crate::{
    foundation::Foundation,
    outline_tests::{Harness, symbol},
    state::{
        actions::ActionId,
        dock::{Side, ToolWindowId},
        menus::{Heading, MENUS, Row},
        outline::Status,
        symbols::glyph,
    },
    structure_window::{BUILD_GATE, ROWS_RENDERED},
};
use gpui::{Modifiers, MouseButton, TestAppContext};
use serde_json::json;

fn names(view: &Foundation) -> Vec<String> {
    let tree = view.structure.model.visible();
    tree.rows()
        .iter()
        .map(|row| tree.get(&row.key).unwrap().name.clone())
        .collect()
}

fn click(h: &mut Harness, selector: &'static str) {
    let center = h.visual.debug_bounds(selector).unwrap().center();
    h.visual
        .simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    h.visual
        .simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    h.visual.run_until_parked();
}

#[gpui::test]
fn cmd_7_shows_structure_on_the_left_and_cmd_1_restores_project(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(
            view.dock.active_on(Side::Left),
            Some(ToolWindowId::Structure)
        );
        assert!(view.tool_window_focused(ToolWindowId::Structure));
        assert!(!view.dock.showing(ToolWindowId::Project));
    });
    h.press("cmd-1");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Project));
        assert!(!view.dock.showing(ToolWindowId::Structure));
    });
    h.close();
}

#[gpui::test]
fn the_stripe_and_view_tool_windows_offer_structure(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    click(&mut h, "stripe-structure");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Structure))
    });
    let view = MENUS.iter().find(|menu| menu.title == "View").unwrap();
    let tool_windows = view
        .rows
        .iter()
        .find_map(|item| match item {
            Row::Submenu {
                title: Heading::ToolWindows,
                rows,
            } => Some(*rows),
            _ => None,
        })
        .unwrap();
    assert!(
        tool_windows
            .iter()
            .any(|item| matches!(item, Row::Action(ActionId::Structure)))
    );
    h.visual.update(|window, app| {
        assert!(window.is_action_available(&crate::actions::Structure, app));
        window.dispatch_action(Box::new(crate::actions::Structure), app);
    });
    h.visual.run_until_parked();
    h.owner.read_with(&h.visual, |view, _| {
        assert!(!view.dock.showing(ToolWindowId::Structure))
    });
    h.close();
}

#[gpui::test]
fn paints_the_hierarchy_with_the_same_kind_glyphs_as_symbol_search(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    assert_eq!(
        [glyph(5).0, glyph(6).0, glyph(13).0],
        [
            "icons/symbol-class.svg",
            "icons/symbol-method.svg",
            "icons/symbol-variable.svg"
        ]
    );
    let class = h
        .visual
        .debug_bounds("structure-glyph-0-icons/symbol-class.svg")
        .unwrap();
    let method = h
        .visual
        .debug_bounds("structure-glyph-1-icons/symbol-method.svg")
        .unwrap();
    let variable = h
        .visual
        .debug_bounds("structure-glyph-2-icons/symbol-variable.svg")
        .unwrap();
    assert!(method.origin.x > class.origin.x);
    assert_eq!(class.origin.x, variable.origin.x);
    h.close();
}

#[gpui::test]
fn flat_symbol_information_renders_as_leaves(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let uri = tempest_lsp::sync::path_to_uri(h.fixture.root.join("a.ts")).unwrap();
    h.answer(
        ".answer",
        json!([{
            "name": "flat", "kind": 12, "containerName": "Outer",
            "location": {"uri": uri.as_str(), "range": {
                "start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}
            }}
        }]),
    );
    h.press("cmd-7");
    h.until(|view| names(view) == ["flat"]);
    assert!(h.visual.debug_bounds("structure-disclosure-0").is_none());
    assert!(
        h.visual
            .debug_bounds("structure-glyph-0-icons/symbol-function.svg")
            .is_some()
    );
    h.close();
}

#[gpui::test]
fn switching_back_builds_the_cached_tree_without_another_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let first = h.document();
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    h.open("b.ts");
    h.until(|view| names(view) == ["Second"]);
    h.switch(first);
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    assert_eq!(
        h.fixture
            .messages()
            .iter()
            .filter(|msg| msg["method"] == "textDocument/documentSymbol")
            .count(),
        2
    );
    h.close();
}

#[gpui::test]
fn a_pending_tree_never_paints_or_selects_a_row_from_the_previous_document(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    let first = h.document();
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    let second = h.open("b.ts");
    h.until(|view| names(view) == ["Second"]);
    let bounds = h.visual.debug_bounds("structure-selected-row-0").unwrap();
    let (stamp, key) = h.owner.read_with(&h.visual, |view, _| {
        (
            view.structure.adopted.unwrap(),
            view.structure.model.visible().rows()[0].key.clone(),
        )
    });
    let (release, gate) = tokio::sync::oneshot::channel();
    BUILD_GATE.with(|slot| *slot.borrow_mut() = Some(gate));
    h.switch(first);
    assert!(h.visual.debug_bounds("structure-row-0").is_none());
    assert!(h.visual.debug_bounds("structure-selected-row-0").is_none());
    assert!(h.visual.debug_bounds("structure-status").is_none());
    h.visual
        .simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    h.visual
        .simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    let owner = h.owner.clone();
    h.visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert_eq!(stamp.document, second);
            assert!(!view.select_structure_row(stamp, &key, window, cx));
            assert_eq!(view.structure.model.visible().selected(), Some(&key));
        })
    });
    release.send(()).unwrap();
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    h.close();
}

fn shows(h: &mut Harness, status: Status, selector: &'static str) {
    h.press("cmd-7");
    h.until(|view| view.active_outline().0 == status);
    if status == Status::Ready {
        h.until(|view| view.structure.adopted.is_some());
    }
    assert!(h.visual.debug_bounds("structure-status").is_some());
    assert!(h.visual.debug_bounds(selector).is_some());
    h.close();
}

#[gpui::test]
fn unsupported_files_show_no_structure(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.open("notes.txt");
    shows(
        &mut h,
        Status::NoLanguage,
        "structure-status-No structure for this file",
    );
}

#[gpui::test]
fn a_missing_server_shows_the_not_running_message(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, true, false, false);
    h.until(Foundation::language_server_not_found);
    shows(
        &mut h,
        Status::NotRunning,
        "structure-status-Language server is not running",
    );
}

#[gpui::test]
fn a_server_starting_up_shows_the_waiting_message(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, true, true, true);
    shows(
        &mut h,
        Status::Waiting,
        "structure-status-Waiting for language server…",
    );
}

#[gpui::test]
fn a_server_without_document_symbols_shows_unavailable(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, false, true, false);
    h.until(Foundation::language_server_ready);
    shows(
        &mut h,
        Status::Unavailable,
        "structure-status-Structure unavailable",
    );
}

#[gpui::test]
fn a_file_without_symbols_shows_the_empty_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(".answer", json!([]));
    shows(
        &mut h,
        Status::Ready,
        "structure-status-No structure for this file",
    );
}

#[gpui::test]
fn fifty_thousand_symbols_paint_only_the_visible_rows(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(
        ".answer",
        json!(
            (0..50_000)
                .map(|i| symbol(&format!("item{i}"), 13, 3, 3, vec![]))
                .collect::<Vec<_>>()
        ),
    );
    ROWS_RENDERED.set(0);
    h.press("cmd-7");
    h.until(|view| view.structure.model.visible().len() == 50_000);
    let painted = ROWS_RENDERED.get();
    assert!((1..200).contains(&painted), "{painted} rows were built");
    assert!(h.visual.debug_bounds("structure-row-0").is_some());
    assert!(h.visual.debug_bounds("structure-row-49999").is_none());
    h.close();
}

#[gpui::test]
fn arrow_keys_move_selection_and_expand_or_collapse_branches(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    assert!(h.visual.debug_bounds("structure-selected-row-0").is_some());
    h.press("left");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(names(view), ["Outer", "leaf"])
    });
    h.press("right down");
    assert!(h.visual.debug_bounds("structure-selected-row-1").is_some());
    h.press("up");
    assert!(h.visual.debug_bounds("structure-selected-row-0").is_some());
    h.close();
}

#[gpui::test]
fn edits_at_a_methods_end_still_resolve_to_its_structure_row(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    h.owner.update(&mut h.visual, |view, cx| {
        let method = &view.active_outline().1.unwrap().data.nodes[1];
        view.select_at(method.range.end, false, false, cx);
    });
    h.write(".mode", b"timeout");
    h.edit("a");
    h.edit("b");
    h.edit("c");
    h.owner.update(&mut h.visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let outline = view.active_outline().1.unwrap();
        let head = doc.selections.selections[0].head;
        let node = outline
            .data
            .innermost_at(outline.snapshot_byte(head))
            .unwrap();
        view.structure.model.reveal(node);
        let tree = view.structure.model.visible();
        assert_eq!(tree.get(tree.selected().unwrap()).unwrap().name, "run");
    });
    h.close();
}

fn open_structure(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::new(cx);
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run", "leaf"]);
    h
}

fn caret(view: &Foundation) -> usize {
    view.documents.active().unwrap().selections.selections[0].head
}

fn selected_name(view: &Foundation) -> Option<&str> {
    let tree = view.structure.model.visible();
    Some(tree.get(tree.selected()?)?.name.as_str())
}

fn method_start(view: &Foundation) -> usize {
    view.active_outline().1.unwrap().data.nodes[1]
        .selection
        .start
}

fn click_method(h: &mut Harness, click_count: usize) {
    let position = h
        .visual
        .debug_bounds("structure-row-1")
        .or_else(|| h.visual.debug_bounds("structure-selected-row-1"))
        .unwrap()
        .center();
    h.visual.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count,
        first_mouse: false,
    });
    h.visual.simulate_event(gpui::MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count,
    });
    h.visual.run_until_parked();
}

fn check_one_back_entry(h: &mut Harness, origin: usize) {
    use crate::state::navigation::Direction::Back;
    h.owner.update(&mut h.visual, |view, _| {
        assert_eq!(
            view.history.target(Back).map(|target| target.byte),
            Some(origin)
        );
        view.history.moved(Back, None);
        assert!(view.history.target(Back).is_none());
    });
}

#[gpui::test]
fn clicking_a_symbol_moves_the_caret_and_keeps_tree_focus(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    click_method(&mut h, 1);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
        assert!(view.tool_window_focused(ToolWindowId::Structure));
    });
    check_one_back_entry(&mut h, origin);
    h.close();
}

#[gpui::test]
fn clicking_a_symbol_after_an_edit_uses_the_live_byte(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    h.write(".mode", b"timeout");
    h.press("escape");
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(0, false, false, cx);
    });
    h.edit("\n\n");
    click_method(&mut h, 1);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view) + 2);
    });
    h.close();
}

#[gpui::test]
fn enter_moves_the_caret_to_the_selected_symbol_and_focuses_the_editor(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    h.press("down enter");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
        assert!(view.editor_focused());
    });
    check_one_back_entry(&mut h, origin);
    h.close();
}

#[gpui::test]
fn double_click_focuses_the_editor_without_a_second_back_entry(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    click_method(&mut h, 1);
    click_method(&mut h, 2);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
        assert!(view.editor_focused());
    });
    check_one_back_entry(&mut h, origin);
    h.close();
}

#[gpui::test]
fn escape_returns_focus_to_the_editor_without_navigating(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    h.press("escape");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.editor_focused());
        assert_eq!(caret(view), origin);
        assert!(
            view.history
                .target(crate::state::navigation::Direction::Back)
                .is_none()
        );
    });
    h.close();
}

#[gpui::test]
fn caret_movement_reveals_the_method_inside_a_collapsed_class(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    click(&mut h, "structure-disclosure-0");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(names(view), ["Outer", "leaf"])
    });
    h.press("escape");
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(method_start(view), false, false, cx);
    });
    h.visual.run_until_parked();
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(names(view), ["Outer", "run", "leaf"]);
        assert_eq!(selected_name(view), Some("run"));
    });
    h.close();
}

#[gpui::test]
fn turning_off_autoscroll_leaves_the_tree_selection_while_the_caret_moves(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    click(&mut h, "structure-autoscroll");
    h.press("escape");
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(method_start(view), false, false, cx);
    });
    h.visual.run_until_parked();
    h.owner.read_with(&h.visual, |view, _| {
        assert!(!view.structure.model.autoscroll);
        assert_eq!(selected_name(view), Some("Outer"));
        assert_eq!(caret(view), method_start(view));
    });
    click(&mut h, "structure-autoscroll");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("run"))
    });
    h.close();
}

#[gpui::test]
fn clicking_a_parent_with_an_overlapping_child_keeps_the_parent_selected(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(
        ".answer",
        json!([symbol(
            "Outer",
            5,
            0,
            2,
            vec![symbol("run", 6, 0, 1, vec![]),]
        )]),
    );
    h.press("cmd-7");
    h.until(|view| names(view) == ["Outer", "run"]);
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(30, false, false, cx);
    });
    h.visual.run_until_parked();
    click(&mut h, "structure-row-0");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), 4);
        assert_eq!(selected_name(view), Some("Outer"));
    });
    h.close();
}

#[gpui::test]
fn navigating_to_a_stale_selection_clamps_it_to_the_edited_buffer(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    h.write(".mode", b"timeout");
    h.press("escape cmd-a");
    h.edit("é");
    let owner = h.owner.clone();
    h.visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert!(
                method_start(view)
                    > view
                        .documents
                        .active()
                        .unwrap()
                        .buffer
                        .as_ref()
                        .unwrap()
                        .len_bytes()
            );
            view.navigate_outline_byte(method_start(view), true, window, cx);
            assert_eq!(caret(view), "é".len());
        });
    });
    h.close();
}

#[gpui::test]
fn autoscroll_keeps_the_method_selected_while_typing_past_its_old_end(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    h.write(".mode", b"timeout");
    h.press("escape");
    h.owner.update(&mut h.visual, |view, cx| {
        let end = view.active_outline().1.unwrap().data.nodes[1].range.end;
        view.select_at(end, false, false, cx);
    });
    for text in ["a", "b", "c"] {
        h.edit(text);
        h.owner.read_with(&h.visual, |view, _| {
            assert_eq!(selected_name(view), Some("run"))
        });
    }
    h.close();
}

fn open_filter_fixture(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::new(cx);
    h.answer(
        ".answer",
        json!([
            symbol(
                "Shelf",
                5,
                0,
                2,
                vec![
                    symbol("returnCode", 6, 1, 1, vec![]),
                    symbol("ZLimit", 7, 1, 1, vec![]),
                    symbol("BField", 8, 1, 1, vec![]),
                ]
            ),
            symbol("retire", 12, 3, 3, vec![]),
            symbol("ân", 13, 3, 3, vec![]),
        ]),
    );
    h.press("cmd-7");
    h.until(|view| names(view).len() == 6);
    h
}

#[gpui::test]
fn typing_filters_matches_and_keeps_unhighlighted_ancestors(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.owner.read_with(&h.visual, |view, _| {
        let tree = view.structure.model.visible();
        let positions: Vec<_> = tree
            .rows()
            .iter()
            .map(|row| tree.get(&row.key).unwrap().positions.as_slice())
            .collect();
        assert_eq!(positions, [&[][..], &[0, 1, 2], &[0, 1, 2]]);
    });
    h.close();
}

#[gpui::test]
fn clearing_the_filter_restores_the_collapsed_branch_and_selection(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    h.press("left down");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(names(view), ["Shelf", "retire", "ân"]);
        assert_eq!(selected_name(view), Some("retire"));
    });
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.press("cmd-a backspace");
    h.until(|view| names(view) == ["Shelf", "retire", "ân"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("retire"));
    });
    h.close();
}

fn open_caret_filter_fixture(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::new(cx);
    h.answer(
        ".answer",
        json!([
            symbol(
                "Shelf",
                5,
                0,
                2,
                vec![symbol("returnCode", 6, 1, 1, vec![])]
            ),
            symbol("leaf", 13, 3, 3, vec![]),
        ]),
    );
    h.press("cmd-7");
    h.until(|view| selected_name(view) == Some("Shelf"));
    h
}

#[gpui::test]
fn clearing_the_filter_follows_a_caret_moved_while_filtering(cx: &mut TestAppContext) {
    let mut h = open_caret_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode"]);
    h.owner.update(&mut h.visual, |view, cx| {
        view.select_at(method_start(view), false, false, cx);
    });
    h.visual.run_until_parked();
    h.press("cmd-a backspace");
    h.until(|view| names(view) == ["Shelf", "returnCode", "leaf"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
        assert_eq!(selected_name(view), Some("returnCode"));
    });
    h.close();
}

#[gpui::test]
fn clearing_the_filter_follows_the_activated_match(cx: &mut TestAppContext) {
    let mut h = open_caret_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode"]);
    h.press("down enter");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
    });
    click(&mut h, "structure-filter");
    h.press("cmd-a backspace");
    h.until(|view| names(view) == ["Shelf", "returnCode", "leaf"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"));
    });
    h.close();
}

#[gpui::test]
fn a_new_query_cancels_the_previous_filter_job(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;

    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    let (release, gate) = tokio::sync::oneshot::channel();
    BUILD_GATE.with(|slot| *slot.borrow_mut() = Some(gate));
    h.visual.simulate_input("r");
    let cancelled = h.owner.read_with(&h.visual, |view, _| {
        view.structure.build_cancellation().unwrap()
    });
    assert!(!cancelled.load(Ordering::Relaxed));
    h.visual.simulate_input("et");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    assert!(cancelled.load(Ordering::Relaxed));
    assert!(release.send(()).is_err());
    h.close();
}

#[gpui::test]
fn clicking_the_filter_targets_its_line_input_and_editor_focus_blurs_it(cx: &mut TestAppContext) {
    let mut h = open_structure(cx);
    click(&mut h, "structure-filter");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.structure_filter_focused());
        assert!(std::ptr::eq(
            view.text_target().unwrap(),
            &view.structure.filter
        ));
    });
    h.visual.update(|window, app| {
        h.owner
            .update(app, |view, cx| view.focus_editor(window, cx));
    });
    h.owner.read_with(&h.visual, |view, _| {
        assert!(!view.structure_filter_focused());
        assert!(view.text_target().is_none());
    });
    h.close();
}

fn mark_filter(h: &mut Harness, text: &str) {
    use gpui::EntityInputHandler;
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
    });
    h.visual.run_until_parked();
}

#[gpui::test]
fn marked_text_is_underlined_and_filters_before_it_is_committed(cx: &mut TestAppContext) {
    use crate::theme_adapter::{ThemeAdapter, color, length};
    use gpui::{Bounds, EntityInputHandler, point, size};

    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    mark_filter(&mut h, "â");
    h.until(|view| names(view) == ["ân"]);
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            assert_eq!(view.structure.filter.text(), "â");
            assert_eq!(view.structure.filter.buffer.serialize(), "");
            let mark = view
                .bounds_for_range(0..1, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            let adapter = cx.global::<ThemeAdapter>();
            let hairline = length(adapter.scales.border.hairline);
            let underline = Bounds::new(
                point(mark.origin.x, mark.bottom() - hairline),
                size(mark.size.width, hairline),
            );
            let snapped = Bounds::from_corners(
                window.pixel_snap_point(underline.origin),
                window.pixel_snap_point(underline.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background == color(adapter.theme.color.text_primary).into()
                    && quad.bounds == snapped
            }));
        });
    });
    h.close();
}

#[gpui::test]
fn enter_while_composing_only_commits_the_mark(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    click(&mut h, "structure-filter");
    mark_filter(&mut h, "â");
    h.until(|view| names(view) == ["ân"]);
    h.press("enter");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.structure.filter.buffer.serialize(), "â");
        assert!(view.structure.filter.composition().is_none());
        assert!(view.structure_filter_focused());
        assert_eq!(caret(view), origin);
    });
    h.close();
}

#[gpui::test]
fn escape_while_composing_preserves_the_existing_query(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    mark_filter(&mut h, "â");
    h.until(|view| names(view).is_empty());
    h.press("escape");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.structure.filter.text(), "ret");
        assert!(view.structure.filter.composition().is_none());
        assert!(view.structure_filter_focused());
    });
    h.close();
}

#[gpui::test]
fn arrow_keys_while_composing_keep_the_tree_selection(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    h.press("down");
    click(&mut h, "structure-filter");
    mark_filter(&mut h, "ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"));
    });
    for key in ["down", "up"] {
        h.press(key);
        h.owner.read_with(&h.visual, |view, _| {
            assert_eq!(selected_name(view), Some("returnCode"), "{key}");
            assert_eq!(view.structure.filter.composition().unwrap().text, "ret");
        });
    }
    h.close();
}

#[gpui::test]
fn tab_while_composing_leaves_the_mark_and_focus_in_the_filter(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    mark_filter(&mut h, "â");
    h.press("tab");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.structure_filter_focused());
        assert_eq!(view.structure.filter.composition().unwrap().text, "â");
    });
    h.close();
}

#[gpui::test]
fn toolbar_toggles_paint_shared_checkboxes_and_change_state_on_click(cx: &mut TestAppContext) {
    use crate::theme_adapter::{ThemeAdapter, color, length};
    use gpui::{Bounds, size};

    let mut h = open_structure(cx);
    let check = |h: &mut Harness, selector, checked| {
        let bounds = h
            .visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing checkbox {selector}"));
        h.visual.update(|window, app| {
            let adapter = app.global::<ThemeAdapter>();
            let edge = length(adapter.scales.metric.commit_checkbox_size);
            assert_eq!(bounds.size, size(edge, edge), "{selector}");
            let bounds = Bounds::from_corners(
                window.pixel_snap_point(bounds.origin),
                window.pixel_snap_point(bounds.bottom_right()),
            )
            .scale(window.scale_factor());
            let fill = color(adapter.theme.color.checkbox_fill_checked).into();
            let shows_checked_fill = window
                .painted_quads()
                .iter()
                .any(|quad| quad.bounds == bounds && quad.background == fill);
            assert_eq!(shows_checked_fill, checked, "{selector}");
        });
    };
    for (row, checkbox, checked) in [
        ("structure-sort", "structure-sort-check", false),
        ("structure-autoscroll", "structure-autoscroll-check", true),
        ("structure-fields", "structure-fields-check", true),
    ] {
        check(&mut h, checkbox, checked);
        click(&mut h, row);
        check(&mut h, checkbox, !checked);
    }
    h.close();
}

#[gpui::test]
fn sorting_reorders_siblings_and_preserves_the_selected_symbol(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    h.press("down");
    click(&mut h, "structure-sort");
    h.until(|view| names(view) == ["retire", "Shelf", "BField", "returnCode", "ZLimit", "ân"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"))
    });
    click(&mut h, "structure-sort");
    h.until(|view| names(view) == ["Shelf", "returnCode", "ZLimit", "BField", "retire", "ân"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"))
    });
    h.close();
}

#[gpui::test]
fn fields_toggle_hides_fields_and_properties_and_preserves_the_selected_symbol(
    cx: &mut TestAppContext,
) {
    let mut h = open_filter_fixture(cx);
    h.press("down");
    click(&mut h, "structure-fields");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire", "ân"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"))
    });
    click(&mut h, "structure-fields");
    h.until(|view| names(view).len() == 6);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"))
    });
    h.close();
}

#[gpui::test]
fn plain_typing_in_the_tree_reaches_its_registered_input_client(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    h.visual.simulate_input("ret");
    assert!(
        h.owner
            .read_with(&h.visual, |view, _| view.structure_filter_focused())
    );
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.structure.filter.text(), "ret");
        assert!(view.structure_filter_focused());
    });
    h.close();
}

#[gpui::test]
fn composition_started_in_the_tree_finishes_in_the_filter(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;

    let mut h = open_filter_fixture(cx);
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let origin = method_start(view);
            view.select_at(origin, false, false, cx);
            assert_eq!(
                view.selected_text_range(false, window, cx).unwrap().range,
                0..0
            );
            view.set_selected_text_range(0..0, window, cx);
            assert_eq!(caret(view), origin);
        });
    });
    mark_filter(&mut h, "a");
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            assert!(view.structure_filter_focused());
            assert_eq!(view.structure.filter.composition().unwrap().text, "a");
            view.replace_text_in_range(None, "â", window, cx);
        });
    });
    h.until(|view| names(view) == ["ân"]);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.structure.filter.buffer.serialize(), "â");
        assert!(view.structure.filter.composition().is_none());
        assert!(view.structure_filter_focused());
    });
    h.close();
}

#[gpui::test]
fn arrows_in_the_tree_move_selection_without_starting_a_filter(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    h.press("down");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"));
        assert!(view.structure_tree_focused());
        assert!(view.text_target().is_none());
    });
    h.press("cmd-a up");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("Shelf"));
        assert!(view.structure.filter.text().is_empty());
        assert!(view.structure_tree_focused());
    });
    h.close();
}

#[gpui::test]
fn arrows_in_the_filter_move_tree_selection_without_editing_the_document(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    let origin = h.owner.read_with(&h.visual, |view, _| caret(view));
    h.press("down");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("returnCode"))
    });
    h.press("up");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(selected_name(view), Some("Shelf"));
        assert_eq!(caret(view), origin);
        assert_eq!(view.documents.active().unwrap().version, 0);
        assert_eq!(view.structure.filter.text(), "ret");
        assert!(view.structure_filter_focused());
    });
    h.close();
}

#[gpui::test]
fn enter_in_the_filter_navigates_to_the_selected_symbol_and_focuses_the_editor(
    cx: &mut TestAppContext,
) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.press("down enter");
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(caret(view), method_start(view));
        assert!(view.editor_focused());
    });
    h.close();
}

#[gpui::test]
fn escape_clears_the_filter_then_returns_focus_to_the_tree(cx: &mut TestAppContext) {
    let mut h = open_filter_fixture(cx);
    click(&mut h, "structure-filter");
    h.visual.simulate_input("ret");
    h.until(|view| names(view) == ["Shelf", "returnCode", "retire"]);
    h.press("escape");
    h.until(|view| names(view).len() == 6);
    h.owner.read_with(&h.visual, |view, _| {
        assert_eq!(view.structure.filter.text(), "");
        assert!(view.structure_filter_focused());
    });
    h.press("escape");
    h.owner.read_with(&h.visual, |view, _| {
        assert!(view.structure_tree_focused());
        assert!(view.text_target().is_none());
    });
    h.close();
}
