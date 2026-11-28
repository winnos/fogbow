use crate::{
    outline_tests::Harness,
    state::{
        actions::ActionId,
        dock::{Side, ToolWindowId},
        menus::{Heading, MENUS, Row},
    },
};
use gpui::{Modifiers, MouseButton, TestAppContext};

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
