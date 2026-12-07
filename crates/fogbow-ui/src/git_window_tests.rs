use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

use crate::{
    git_test_support::Fixture,
    git_tests::mount,
    state::{
        dock::{Side, ToolWindowId},
        git_window::Tab,
    },
};

#[gpui::test]
fn cmd_9_toggles_the_git_window_in_a_repository(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    let window = cx.update(|app| app.windows()[0]);
    let mut visual = VisualTestContext::from_window(window, cx);

    visual.simulate_keystrokes("cmd-9");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dock.active_on(Side::Bottom), Some(ToolWindowId::Git));
        assert!(view.git_tab_showing(Tab::Log));
        assert!(view.git_window_focused());
    });
    assert!(visual.debug_bounds("dock-tab-git").is_some());

    visual.simulate_keystrokes("cmd-9");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(!view.dock.showing(ToolWindowId::Git));
        assert!(!view.git_window_focused());
    });
}

#[gpui::test]
fn each_tab_shows_its_empty_state(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let owner = mount(&fixture, cx);
    let window = cx.update(|app| app.windows()[0]);
    let mut visual = VisualTestContext::from_window(window, cx);
    let stripe = visual.debug_bounds("stripe-git").unwrap().center();
    visual.simulate_mouse_down(stripe, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(stripe, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("git-empty-No commits yet").is_some());
    assert!(visual.debug_bounds("git-tab-History").is_none());

    let stash = visual.debug_bounds("git-tab-Stash").unwrap().center();
    visual.simulate_mouse_down(stash, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(stash, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    assert!(owner.read_with(&visual, |view, _| view.git_tab_showing(Tab::Stash)));
    assert!(visual.debug_bounds("git-empty-No stashes").is_some());
    assert!(visual.debug_bounds("git-empty-No commits yet").is_none());
}
