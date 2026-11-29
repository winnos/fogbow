use crate::{
    actions,
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, editor_groups::GroupId, git_markers::Base},
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    Bounds, Entity, EntityInputHandler, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent,
    TestAppContext, TouchPhase, VisualTestContext, point, size,
};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};
use tempest_text::{Buffer, Selection};

type PaneRows = BTreeMap<GroupId, Vec<String>>;

thread_local! {
    static ROWS: RefCell<Option<PaneRows>> = const { RefCell::new(None) };
}

pub(crate) fn observe_rows(pane: GroupId, text: impl FnOnce() -> Vec<String>) {
    ROWS.with(|rows| {
        if let Some(rows) = rows.borrow_mut().as_mut() {
            rows.insert(pane, text());
        }
    });
}

fn draw(visual: &mut VisualTestContext) -> PaneRows {
    ROWS.with(|rows| rows.replace(Some(BTreeMap::new())));
    visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    ROWS.with(|rows| rows.take().unwrap())
}

fn element_bounds(visual: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    // The test context takes static debug selectors.
    visual.debug_bounds(selector.leak())
}

fn groups(owner: &Entity<Foundation>, visual: &VisualTestContext) -> [GroupId; 2] {
    owner.read_with(visual, |view, _| {
        view.documents.groups.order().try_into().unwrap()
    })
}

fn focused(owner: &Entity<Foundation>, visual: &VisualTestContext) -> GroupId {
    owner.read_with(visual, |view, _| view.documents.groups.focused())
}

fn long_file() -> String {
    (0..200).map(|line| format!("row{line}();\n")).collect()
}

fn scroll_y(owner: &Entity<Foundation>, visual: &VisualTestContext, group: GroupId) -> f32 {
    owner.read_with(visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .view_of(group)
            .viewport
            .borrow()
            .y
    })
}

#[gpui::test]
fn split_right_shows_the_same_document_twice(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    let rows_before = draw(&mut visual);
    visual.dispatch_action(actions::SplitRight);
    let rows_after = draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    assert_eq!(rows_after[&left], rows_before[&left]);
    assert_eq!(rows_after[&left], rows_after[&right]);
    let left_bounds = element_bounds(&mut visual, format!("editor-group-{left}")).unwrap();
    let right_bounds = element_bounds(&mut visual, format!("editor-group-{right}")).unwrap();
    assert!(right_bounds.left() > left_bounds.right());
    assert_eq!(left_bounds.top(), right_bounds.top());
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        for group in [left, right] {
            assert_eq!(
                view.documents.groups.group(group).unwrap().active,
                view.documents.active
            );
        }
    });
}

#[gpui::test]
fn each_pane_keeps_its_own_caret_selection_and_scroll(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, long_file().as_bytes());
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    visual.simulate_keystrokes("right shift-right");
    draw(&mut visual);
    owner.update(&mut visual, |view, cx| view.scroll_editor(0., 800., cx));
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let left = doc.view_of(left);
        let right = doc.view_of(right);
        assert_eq!(left.selections.selections[0], Selection::caret(0));
        assert_eq!(
            right.selections.selections[0],
            Selection { anchor: 1, head: 2 }
        );
        assert_eq!(left.viewport.borrow().y, 0.);
        assert_eq!(right.viewport.borrow().y, 800.);
    });
    visual.dispatch_action(actions::FocusPreviousSplit);
    assert_eq!(state(&owner, &visual).1, Selection::caret(0));
}

#[gpui::test]
fn each_pane_keeps_its_own_folds(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"function f() {\n  body();\n}\nbelow();\n");
    visual.dispatch_action(actions::SplitRight);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let rows = draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    assert!(rows[&left].iter().any(|line| line.contains("body()")));
    assert!(!rows[&right].iter().any(|line| line.contains("body()")));
}

#[gpui::test]
fn typing_in_one_pane_updates_the_other(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.dispatch_action(actions::SplitRight);
    visual.simulate_input("x");
    let rows = draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    for group in [left, right] {
        assert_eq!(rows[&group][0], "xalpha");
    }
}

fn top_text(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    group: GroupId,
) -> (usize, String, f32) {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let (byte, remainder) = doc.view_of(group).viewport.borrow().top_text.unwrap();
        (
            buffer.byte_to_line(byte),
            buffer.line(buffer.byte_to_line(byte)).unwrap().to_string(),
            remainder,
        )
    })
}

#[gpui::test]
fn an_edit_above_keeps_the_other_panes_top_text(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, long_file().as_bytes());
    draw(&mut visual);
    owner.update(&mut visual, |view, cx| view.scroll_editor(0., 843., cx));
    draw(&mut visual);
    visual.dispatch_action(actions::SplitRight);
    let [left, _] = groups(&owner, &visual);
    let (line, text, remainder) = top_text(&owner, &visual, left);
    assert!(line > 20);
    assert_eq!(state(&owner, &visual).1.head, 0);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, &"newRow();\n".repeat(10), window, cx);
        })
    });
    draw(&mut visual);
    assert_eq!(
        top_text(&owner, &visual, left),
        (line + 10, text, remainder)
    );
}

#[gpui::test]
fn clicking_an_unfocused_pane_focuses_it_before_placing_the_caret(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.dispatch_action(actions::SplitRight);
    draw(&mut visual);
    let [left, _] = groups(&owner, &visual);
    let bounds = element_bounds(&mut visual, format!("group-{left}-editor-region")).unwrap();
    let first_row = owner.read_with(&visual, |_, cx| {
        let theme = cx.global::<ThemeAdapter>();
        length(theme.scales.space.step_1 + theme.scales.typography.code_md.line / 2.)
    });
    visual.simulate_click(
        point(bounds.center().x, bounds.top() + first_row),
        Modifiers::default(),
    );
    assert_eq!(focused(&owner, &visual), left);
    assert_eq!(state(&owner, &visual).1, Selection::caret(5));
}

#[gpui::test]
fn scrolling_over_an_unfocused_pane_scrolls_that_pane(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, long_file().as_bytes());
    visual.dispatch_action(actions::SplitRight);
    draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    let position = element_bounds(&mut visual, format!("group-{left}-editor-region"))
        .unwrap()
        .center();
    visual.simulate_mouse_move(position, None, Modifiers::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(length(0.), length(-90.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    visual.run_until_parked();
    assert_eq!(scroll_y(&owner, &visual, left), 90.);
    assert_eq!(scroll_y(&owner, &visual, right), 0.);
    assert_eq!(focused(&owner, &visual), right);
}

#[gpui::test]
fn two_panes_on_one_document_settle_their_syntax_requests(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, long_file().as_bytes());
    visual.dispatch_action(actions::SplitRight);
    draw(&mut visual);
    owner.update(&mut visual, |view, cx| view.scroll_editor(0., 2_000., cx));
    draw(&mut visual);
    visual.run_until_parked();
    let before = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let desired = doc.syntax.desired();
        assert_eq!(desired.len(), 2);
        assert_eq!(desired[0].start, 0);
        assert!(desired[1].start > desired[0].end);
        assert!(doc.syntax.ready(doc.version, &desired));
        (doc.syntax.generation, desired)
    });
    for _ in 0..2 {
        draw(&mut visual);
        visual.run_until_parked();
        assert_eq!(
            owner.read_with(&visual, |view, _| {
                let doc = view.documents.active().unwrap();
                (doc.syntax.generation, doc.syntax.desired())
            }),
            before
        );
    }
}

#[gpui::test]
fn only_the_focused_pane_owns_text_input_bounds(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.dispatch_action(actions::SplitRight);
    draw(&mut visual);
    visual.dispatch_action(actions::FocusPreviousSplit);
    draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    assert_eq!(focused(&owner, &visual), left);
    let region = visual.debug_bounds("editor-region").unwrap();
    let other = element_bounds(&mut visual, format!("group-{right}-editor-region")).unwrap();
    let drawn = owner.read_with(&visual, |view, _| view.input.bounds.unwrap().1);
    assert_eq!(drawn, region);
    assert_ne!(drawn, other);
}

#[gpui::test]
fn split_down_stacks_the_panes(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.simulate_resize(size(length(1000.), length(600.)));
    visual.dispatch_action(actions::SplitDown);
    draw(&mut visual);
    let [top, bottom] = groups(&owner, &visual);
    let upper = element_bounds(&mut visual, format!("editor-group-{top}")).unwrap();
    let lower = element_bounds(&mut visual, format!("editor-group-{bottom}")).unwrap();
    assert!(lower.top() > upper.bottom());
    assert_eq!(upper.left(), lower.left());
    let handle = visual.debug_bounds("editor-group-splitter-[]-0").unwrap();
    drag_splitter(
        &mut visual,
        handle.center(),
        point(handle.center().x, upper.top()),
    );
    draw(&mut visual);
    let minimum = owner.read_with(&visual, |_, cx| {
        length(
            cx.global::<ThemeAdapter>()
                .scales
                .metric
                .dock_editor_min_height,
        )
    });
    assert_eq!(
        element_bounds(&mut visual, format!("editor-group-{top}"))
            .unwrap()
            .size
            .height,
        minimum
    );
}

fn drag_splitter(
    visual: &mut VisualTestContext,
    start: gpui::Point<Pixels>,
    end: gpui::Point<Pixels>,
) {
    let modifiers = Modifiers::default();
    visual.simulate_mouse_down(start, MouseButton::Left, modifiers);
    visual.simulate_mouse_move(end, MouseButton::Left, modifiers);
    visual.simulate_mouse_up(end, MouseButton::Left, modifiers);
}

#[gpui::test]
fn the_splitter_respects_the_minimum_pane_width(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.simulate_resize(size(length(1000.), length(800.)));
    visual.dispatch_action(actions::SplitRight);
    draw(&mut visual);
    let [left, right] = groups(&owner, &visual);
    let splitter = visual.debug_bounds("editor-group-splitter-[]-0").unwrap();
    let minimum = owner.read_with(&visual, |_, cx| {
        length(
            cx.global::<ThemeAdapter>()
                .scales
                .metric
                .dock_editor_min_width,
        )
    });
    let target = point(splitter.left() - length(450.), splitter.center().y);
    drag_splitter(&mut visual, splitter.center(), target);
    draw(&mut visual);
    assert_eq!(
        element_bounds(&mut visual, format!("editor-group-{left}"))
            .unwrap()
            .size
            .width,
        minimum
    );
    assert!(
        element_bounds(&mut visual, format!("editor-group-{right}"))
            .unwrap()
            .size
            .width
            > minimum
    );
}

fn open_diff(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    owner.update(visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        view.open_perf_diff(
            doc.path.clone(),
            Arc::new(Base {
                head: Some(b"before\n".to_vec()),
                index: None,
                filtered: false,
            }),
            Buffer::new("after\n"),
            cx,
        );
    });
    visual.run_until_parked();
    draw(visual);
}

#[gpui::test]
fn split_is_disabled_for_a_diff_tab(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    open_diff(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().diff().is_some());
        assert!(
            !ActionId::SplitRight
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(
            !ActionId::SplitDown
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    visual.dispatch_action(actions::SplitRight);
    assert!(!owner.read_with(&visual, |view, _| view.documents.groups.is_split()));
}

#[gpui::test]
fn a_diff_tab_in_an_unfocused_group_is_not_blank(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    open_diff(&owner, &mut visual);
    let [left, right] = groups(&owner, &visual);
    let diff = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    visual.dispatch_action(actions::FocusPreviousSplit);
    draw(&mut visual);
    assert_eq!(focused(&owner, &visual), left);
    assert!(element_bounds(&mut visual, format!("group-{right}-document-tab-{diff}")).is_some());
    assert!(visual.debug_bounds("diff-viewport").is_none());
    let placeholder = element_bounds(&mut visual, format!("group-{right}-click-to-show")).unwrap();
    visual.simulate_click(placeholder.center(), Modifiers::default());
    draw(&mut visual);
    assert_eq!(focused(&owner, &visual), right);
    assert!(visual.debug_bounds("diff-viewport").is_some());
}

#[gpui::test]
fn deleting_a_folded_block_in_one_pane_removes_the_fold_in_the_other(cx: &mut TestAppContext) {
    let text = "//#region Section\nwork();\n//#endregion\nbelow();\n";
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.dispatch_action(actions::SplitRight);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let [left, right] = groups(&owner, &visual);
    assert!(
        !draw(&mut visual)[&right]
            .iter()
            .any(|line| line.contains("work()"))
    );
    visual.dispatch_action(actions::FocusPreviousSplit);
    let start = text.find("//#endregion").unwrap();
    let end = start + "//#endregion".len();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert_eq!(view.documents.groups.focused(), left);
            view.replace_text_in_range(Some(start..end), "", window, cx);
            assert!(
                !view
                    .documents
                    .active()
                    .unwrap()
                    .view_of(right)
                    .folds
                    .is_empty()
            );
        })
    });
    draw(&mut visual);
    visual.run_until_parked();
    let rows = draw(&mut visual);
    assert!(rows[&right].iter().any(|line| line.contains("work()")));
    owner.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .view_of(right)
                .folds
                .is_empty()
        );
    });
}

#[gpui::test]
fn one_group_renders_the_same_selectors_as_before(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    assert_eq!(draw(&mut visual).len(), 1);
    let (document, group) = owner.read_with(&visual, |view, _| {
        (
            view.documents.active.unwrap(),
            view.documents.groups.focused(),
        )
    });
    for selector in [
        "tabstrip".into(),
        format!("document-tab-{document}"),
        "editor-region".into(),
    ] {
        assert!(
            element_bounds(&mut visual, selector.clone()).is_some(),
            "{selector}"
        );
        assert!(element_bounds(&mut visual, format!("group-{group}-{selector}")).is_none());
    }
    assert!(element_bounds(&mut visual, format!("editor-group-{group}")).is_none());
}

#[test]
fn the_split_keys_reach_their_actions() {
    let map = crate::state::keymap::Keymap::default();
    for (action, stroke) in [
        (ActionId::SplitRight, "cmd-\\"),
        (ActionId::FocusNextSplit, "alt-tab"),
        (ActionId::FocusPreviousSplit, "alt-shift-tab"),
    ] {
        assert_eq!(map.effective_shortcut(action).unwrap().keystroke(), stroke);
    }
    assert!(map.effective_shortcut(ActionId::SplitDown).is_none());
}

#[gpui::test]
fn cmd_backslash_splits_right(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\nbeta\n");
    visual.simulate_keystrokes("cmd-\\");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.groups.order().len(), 2);
    });
}

#[gpui::test]
fn shift_cmd_backslash_still_goes_to_the_matching_bracket(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"g(alpha);");
    visual.simulate_keystrokes("right cmd-|");
    assert_eq!(state(&owner, &visual).1, Selection::caret(7));
    assert!(!owner.read_with(&visual, |view, _| view.documents.groups.is_split()));
}

#[gpui::test]
fn alt_tab_and_alt_shift_tab_cycle_split_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    for (key, group) in [
        ("alt-tab", left),
        ("alt-tab", right),
        ("alt-shift-tab", left),
    ] {
        visual.simulate_keystrokes(key);
        assert_eq!(focused(&owner, &visual), group);
    }
    visual.dispatch_action(actions::SplitDown);
    let order = owner.read_with(&visual, |view, _| view.documents.groups.order());
    assert_eq!(order.len(), 3);
    assert_eq!(focused(&owner, &visual), order[1]);
    for (key, group) in [
        ("alt-tab", order[2]),
        ("alt-tab", order[0]),
        ("alt-shift-tab", order[2]),
    ] {
        visual.simulate_keystrokes(key);
        assert_eq!(focused(&owner, &visual), group);
    }
}

#[gpui::test]
fn alt_tab_does_nothing_with_one_group(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    let group = focused(&owner, &visual);
    let before = state(&owner, &visual);
    visual.simulate_keystrokes("alt-tab");
    assert_eq!(state(&owner, &visual), before);
    assert_eq!(focused(&owner, &visual), group);
}

#[gpui::test]
fn tab_and_ctrl_tab_keep_their_actions_in_a_split(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    let second = temp.path().join("b.ts");
    std::fs::write(&second, b"beta\n").unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(second, cx));
    visual.run_until_parked();
    visual.dispatch_action(actions::SplitRight);
    visual.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &visual).0, "    beta\n");
    visual.simulate_keystrokes("ctrl-tab");
    owner.read_with(&visual, |view, _| {
        assert!(
            view.popup
                .as_ref()
                .is_some_and(|popup| popup.tabs.is_some())
        );
    });
}

#[gpui::test]
fn alt_tab_while_composing_leaves_the_composition_alone(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
        })
    });
    visual.run_until_parked();
    let group = focused(&owner, &visual);
    for key in ["alt-tab", "alt-shift-tab"] {
        visual.simulate_keystrokes(key);
        assert_eq!(focused(&owner, &visual), group);
        assert_eq!(state(&owner, &visual).0, "alpha\n");
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.composition().unwrap().text, "tiế")
        });
    }
}

#[gpui::test]
fn closing_a_tab_shown_elsewhere_keeps_the_document_and_asks_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.simulate_keystrokes("x");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    let id = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    owner.update(&mut visual, |view, cx| {
        view.close_group_document(left, id, cx)
    });
    owner.read_with(&visual, |view, _| {
        assert!(view.dialog.is_none());
        assert!(view.documents.get(id).unwrap().dirty);
        assert_eq!(view.documents.groups.showing(id), [right]);
        assert_eq!(view.documents.groups.focused(), right);
    });
}

#[gpui::test]
fn close_all_with_a_dirty_tab_shown_elsewhere_asks_for_none(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.simulate_keystrokes("x");
    visual.dispatch_action(actions::SplitRight);
    let [left, _] = groups(&owner, &visual);
    visual.dispatch_action(actions::CloseAll);
    owner.read_with(&visual, |view, _| {
        assert!(view.dialog.is_none());
        let doc = view.documents.active().unwrap();
        assert!(doc.dirty);
        assert_eq!(view.documents.groups.showing(doc.id), [left]);
    });
}

fn open_test_tab(
    temp: &tempfile::TempDir,
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    name: &str,
) -> crate::state::documents::DocumentId {
    let path = temp.path().join(name);
    std::fs::write(&path, "const line = 1;\n").unwrap();
    owner.update(visual, |view, cx| view.open_document(path, cx));
    visual.run_until_parked();
    owner.read_with(visual, |view, _| view.documents.active.unwrap())
}

#[gpui::test]
fn split_and_move_right_moves_the_tab_instead_of_copying(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    let original = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    let moving = open_test_tab(&temp, &owner, &mut visual, "moving.ts");
    visual.simulate_keystrokes("right right");
    let viewport = owner.read_with(&visual, |view, _| {
        view.documents.active().unwrap().viewport.clone()
    });
    visual.dispatch_action(actions::SplitAndMoveRight);
    let [left, right] = groups(&owner, &visual);
    owner.read_with(&visual, |view, _| {
        let docs = &view.documents;
        assert_eq!(docs.groups.group(left).unwrap().tabs, [original]);
        assert_eq!(docs.groups.group(right).unwrap().tabs, [moving]);
        assert_eq!(docs.groups.focused(), right);
        assert_eq!(docs.active, Some(moving));
        assert_eq!(docs.tabs.len(), 2);
        let doc = docs.active().unwrap();
        assert_eq!(doc.selections.selections[0], Selection::caret(2));
        assert!(std::rc::Rc::ptr_eq(&doc.viewport, &viewport));
        for id in [ActionId::SplitAndMoveRight, ActionId::SplitAndMoveDown] {
            assert!(!id.spec().enabled(&view.action_context(), true));
        }
    });
}

#[gpui::test]
fn move_tab_to_other_split_targets_the_next_group(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    visual.dispatch_action(actions::SplitDown);
    let third = focused(&owner, &visual);
    visual.dispatch_action(actions::FocusPreviousSplit);
    assert_eq!(focused(&owner, &visual), right);
    let moving = open_test_tab(&temp, &owner, &mut visual, "moving.ts");
    visual.dispatch_action(actions::MoveTabToOtherSplit);
    owner.read_with(&visual, |view, _| {
        let docs = &view.documents;
        assert_eq!(docs.groups.order(), [left, right, third]);
        assert_eq!(docs.groups.showing(moving), [third]);
        assert_eq!(docs.groups.focused(), third);
        assert_eq!(docs.active, Some(moving));
    });
}

#[gpui::test]
fn closing_the_last_membership_of_a_dirty_document_asks(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let moving = open_test_tab(&temp, &owner, &mut visual, "dirty.ts");
    visual.simulate_keystrokes("x");
    visual.dispatch_action(actions::CloseTab);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().document, Some(moving));
        assert!(view.documents.get(moving).unwrap().dirty);
    });
}

#[gpui::test]
fn closing_a_groups_last_tab_removes_the_group(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    visual.simulate_keystrokes("right");
    let id = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    owner.update(&mut visual, |view, cx| {
        view.close_group_document(right, id, cx)
    });
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.groups.order(), [left]);
        assert_eq!(view.documents.active, Some(id));
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0],
            Selection::caret(0)
        );
    });
}

#[gpui::test]
fn close_others_and_close_all_are_group_scoped(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    let shared = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    let private = open_test_tab(&temp, &owner, &mut visual, "private.ts");
    visual.dispatch_action(actions::CloseOthers);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.groups.group(right).unwrap().tabs, [private]);
        assert_eq!(view.documents.groups.group(left).unwrap().tabs, [shared]);
    });
    visual.dispatch_action(actions::CloseAll);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.groups.order(), [left]);
        assert_eq!(view.documents.active, Some(shared));
        assert_eq!(view.open_document_ids(), [shared]);
    });
}

#[gpui::test]
fn unsplit_and_unsplit_all_merge_groups(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    let first = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    let second = open_test_tab(&temp, &owner, &mut visual, "second.ts");
    visual.dispatch_action(actions::SplitDown);
    let third = open_test_tab(&temp, &owner, &mut visual, "third.ts");
    visual.simulate_keystrokes("right right");
    visual.dispatch_action(actions::Unsplit);
    owner.read_with(&visual, |view, _| {
        let docs = &view.documents;
        assert_eq!(docs.groups.order(), [left, right]);
        assert_eq!(docs.groups.focused(), left);
        assert_eq!(
            docs.groups.group(left).unwrap().tabs,
            [first, second, third]
        );
        assert_eq!(docs.groups.group(right).unwrap().tabs, [first, second]);
    });
    visual.dispatch_action(actions::UnsplitAll);
    owner.read_with(&visual, |view, _| {
        let docs = &view.documents;
        assert_eq!(docs.groups.order(), [left]);
        assert_eq!(
            docs.groups.group(left).unwrap().tabs,
            [first, second, third]
        );
        assert_eq!(
            docs.get(third).unwrap().view_of(left).selections.selections[0],
            Selection::caret(2)
        );
    });
}

#[gpui::test]
fn split_move_actions_are_disabled_for_a_diff_tab_in_a_split(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    open_diff(&owner, &mut visual);
    let [_, right] = groups(&owner, &visual);
    owner.read_with(&visual, |view, _| {
        let context = view.action_context();
        assert_eq!(context.editor_group_tab_count, Some(2));
        for id in [
            ActionId::SplitAndMoveRight,
            ActionId::SplitAndMoveDown,
            ActionId::MoveTabToOtherSplit,
        ] {
            assert!(!id.spec().enabled(&context, true));
        }
    });
    visual.dispatch_action(actions::MoveTabToOtherSplit);
    assert_eq!(focused(&owner, &visual), right);
}

#[gpui::test]
fn shift_enter_in_the_project_tree_opens_the_selection_in_the_other_split(cx: &mut TestAppContext) {
    use crate::state::focus::FocusRegion;
    let (temp, owner, mut visual) = setup(cx, b"alpha\n");
    let root = temp.path().canonicalize().unwrap();
    let selected = root.join("selected.ts");
    let folder = root.join("folder");
    std::fs::write(&selected, "const selected = 1;\n").unwrap();
    std::fs::create_dir(&folder).unwrap();
    owner.update(&mut visual, |view, cx| view.open_project(root, cx));
    visual.run_until_parked();
    let source = focused(&owner, &visual);
    let select = |visual: &mut VisualTestContext, path: &std::path::Path| {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.focus_region(FocusRegion::Tree, window, cx);
                view.project.as_ref().unwrap().update(cx, |tree, cx| {
                    let key = tree.state.key_for_path(path).unwrap();
                    tree.state.select(key);
                    cx.notify();
                });
            });
        });
    };
    select(&mut visual, &folder);
    visual.simulate_keystrokes("shift-enter");
    assert!(!owner.read_with(&visual, |view, _| view.documents.groups.is_split()));

    select(&mut visual, &selected);
    visual.simulate_keystrokes("shift-enter");
    visual.run_until_parked();
    let [left, right] = groups(&owner, &visual);
    assert_eq!(left, source);
    owner.read_with(&visual, |view, _| {
        let docs = &view.documents;
        assert_eq!(docs.groups.focused(), right);
        let open = docs.active().unwrap();
        assert_eq!(open.path, selected);
        assert_eq!(docs.groups.showing(open.id), [right]);
        assert!(
            docs.get(docs.groups.group(left).unwrap().active.unwrap())
                .unwrap()
                .path
                .ends_with("a.ts")
        );
    });
}

#[gpui::test]
fn shift_enter_in_the_editor_still_inserts_a_line_break(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.simulate_keystrokes("shift-enter");
    assert_eq!(state(&owner, &visual).0, "\nalpha\n");
    assert!(!owner.read_with(&visual, |view, _| view.documents.groups.is_split()));
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        })
    });
    visual.run_until_parked();
}

fn click_first_row(owner: &Entity<Foundation>, visual: &mut VisualTestContext, group: GroupId) {
    draw(visual);
    let bounds = element_bounds(visual, format!("group-{group}-editor-region")).unwrap();
    let first_row = owner.read_with(visual, |_, cx| {
        let theme = cx.global::<ThemeAdapter>();
        length(theme.scales.space.step_1 + theme.scales.typography.code_md.line / 2.)
    });
    visual.simulate_click(
        point(bounds.center().x, bounds.top() + first_row),
        Modifiers::default(),
    );
}

fn assert_committed_in(owner: &Entity<Foundation>, visual: &VisualTestContext, group: GroupId) {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "alphatiê\n");
        assert_eq!(
            doc.view_of(group).selections.selections,
            [Selection::caret(9)]
        );
        assert!(view.input.composition.is_none());
    });
}

#[gpui::test]
fn clicking_the_other_split_while_composing_commits_the_marked_text(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    visual.simulate_keystrokes("cmd-right");
    mark(&owner, &mut visual, "tiê");
    click_first_row(&owner, &mut visual, left);
    assert_eq!(focused(&owner, &visual), left);
    assert_committed_in(&owner, &visual, right);
}

#[gpui::test]
fn clicking_a_tab_of_the_other_split_while_composing_commits_the_marked_text(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup(cx, b"alpha\n");
    visual.dispatch_action(actions::SplitRight);
    let [left, right] = groups(&owner, &visual);
    let id = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    visual.simulate_keystrokes("cmd-right");
    mark(&owner, &mut visual, "tiê");
    draw(&mut visual);
    let tab = element_bounds(&mut visual, format!("group-{left}-document-tab-{id}")).unwrap();
    visual.simulate_click(tab.center(), Modifiers::default());
    assert_eq!(focused(&owner, &visual), left);
    assert_committed_in(&owner, &visual, right);
}
