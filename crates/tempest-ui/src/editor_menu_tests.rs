use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::actions::ActionId,
};
use gpui::{Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};
use tempest_text::Selection;

fn at(owner: &Entity<Foundation>, v: &mut VisualTestContext, offset: usize) -> Point<Pixels> {
    v.update(|window, cx| {
        let view = owner.read(cx);
        view.input_range_bounds(offset..offset, view.input.bounds.unwrap().1, window, cx)
            .unwrap()
            .center()
    })
}
fn dismiss(v: &mut VisualTestContext) {
    v.simulate_keystrokes("escape");
    v.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    v.run_until_parked();
}
#[gpui::test]
fn right_click_inside_the_selection_keeps_it_and_return_copies(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"hello world");
    for control in [false, true] {
        owner.update(&mut v, |view, cx| {
            view.select_at(5, false, false, cx);
            view.select_at(0, true, false, cx);
        });
        v.run_until_parked();
        let point = at(&owner, &mut v, 2);
        v.simulate_mouse_down(
            point,
            if control {
                MouseButton::Left
            } else {
                MouseButton::Right
            },
            Modifiers {
                control,
                ..Default::default()
            },
        );
        v.run_until_parked();
        assert!(
            v.debug_bounds("menu-panel-0").is_some(),
            "editor context menu missing"
        );
        assert_eq!(state(&owner, &v).1, Selection { anchor: 5, head: 0 });
        v.simulate_keystrokes("down down enter"); // Definition disabled; Cut, Copy.
        assert_eq!(
            v.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            "hello"
        );
        assert_eq!(state(&owner, &v).0, "hello world");
        owner.read_with(&v, |view, _| assert!(view.menu.is_none()));
    }
}
#[gpui::test]
fn right_click_outside_the_selection_moves_the_caret(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"hello world");
    owner.update(&mut v, |view, cx| {
        view.select_at(0, false, false, cx);
        view.select_at(5, true, false, cx);
    });
    v.run_until_parked();
    let point = at(&owner, &mut v, 8);
    v.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    assert_eq!(state(&owner, &v).1, Selection { anchor: 8, head: 8 });
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows.iter().map(|row| row.action).collect::<Vec<_>>(),
            [
                Some(ActionId::GoToDefinition),
                None,
                Some(ActionId::Cut),
                Some(ActionId::Copy),
                Some(ActionId::Paste),
                Some(ActionId::PasteFromHistory),
                Some(ActionId::FindUsages),
                Some(ActionId::SurroundWith),
                Some(ActionId::ToggleBookmark),
                Some(ActionId::ToggleBookmarkWithMnemonic),
                Some(ActionId::AskAgentAboutSelection),
            ]
        );
        assert_eq!(
            rows.iter().map(|row| row.enabled).collect::<Vec<_>>(),
            [
                false, false, true, true, true, true, false, true, false, false, false
            ]
        );
    });
    dismiss(&mut v);
    assert_eq!(state(&owner, &v).1.head, 8);
}
#[gpui::test]
fn editor_context_cut_and_paste_use_the_shared_transaction_actions(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"hello world");
    v.simulate_keystrokes("cmd-a");
    let point = at(&owner, &mut v, 2);
    v.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    assert!(v.debug_bounds("menu-panel-0").is_some());
    let cut = v.debug_bounds("menu-row-0-2").unwrap();
    v.simulate_click(cut.center(), Modifiers::default());
    assert_eq!(state(&owner, &v).0, "");
    assert_eq!(
        v.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "hello world"
    );
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "hello world");
    let point = at(&owner, &mut v, 11);
    v.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    v.simulate_keystrokes("down down down enter"); // Cut, Copy, then Paste.
    assert_eq!(state(&owner, &v).0, "hello worldhello world");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "hello world");
}
#[gpui::test]
fn editor_menu_disables_cut_and_paste_in_read_only_tabs(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, &[255, b'x']);
    v.simulate_keystrokes("cmd-a");
    let before = state(&owner, &v);
    let point = at(&owner, &mut v, 0);
    v.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let rows = &view
            .menu
            .as_ref()
            .expect("editor context menu")
            .state
            .levels[0]
            .rows;
        assert_eq!(
            rows.iter().map(|row| row.enabled).collect::<Vec<_>>(),
            [
                false, false, false, true, false, false, false, false, false, false, false
            ]
        );
    });
    v.simulate_keystrokes("down enter");
    assert_eq!(state(&owner, &v), before);
    assert_eq!(
        v.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        before.0
    );
}
