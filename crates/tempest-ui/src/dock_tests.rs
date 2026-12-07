use crate::{
    actions,
    foundation::Foundation,
    input::tests::{setup, state},
    project_switch,
    state::{
        dock::{Side, ToolWindowId},
        focus::FocusRegion,
        settings::Settings,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{
    AppContext, ClipboardItem, Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    PlatformInput, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::Root;

fn init(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        app.bind_keys(actions::key_bindings(app));
    });
}

fn shell(cx: &mut TestAppContext) -> (Entity<Foundation>, VisualTestContext) {
    init(cx);
    let window = cx.add_window(|window, cx| Foundation::new(window, cx));
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    (owner, VisualTestContext::from_window(window.into(), cx))
}

fn click(target: &'static str, v: &mut VisualTestContext) {
    let at = v.debug_bounds(target).unwrap().center();
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    v.run_until_parked();
}

#[gpui::test]
fn option_f12_opens_the_dock_on_terminal_and_focuses_it(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    assert!(v.debug_bounds("dock").is_none());
    v.simulate_keystrokes("alt-f12");
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Terminal));
        assert!(view.dock_focused());
    });
    assert!(v.debug_bounds("dock-empty").is_some());
    let dock = v.debug_bounds("dock").unwrap();
    let editor = v.debug_bounds("editor-column").unwrap();
    let status = v.debug_bounds("statusbar").unwrap();
    assert_eq!(editor.bottom(), dock.top());
    assert_eq!(dock.bottom(), status.top());
    assert_eq!(dock.left(), v.debug_bounds("stripe").unwrap().right());
    assert_eq!(dock.right(), v.debug_bounds("stripe-right").unwrap().left());
}

#[gpui::test]
fn the_same_key_on_the_focused_tab_hides_the_dock_and_focuses_the_editor(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("alt-f12 alt-f12");
    owner.read_with(&v, |view, _| {
        assert!(!view.dock.visible_on(crate::state::dock::Side::Bottom));
        assert!(view.editor_focused());
    });
    assert!(v.debug_bounds("dock").is_none());
}

#[gpui::test]
fn command_4_switches_to_the_run_tab(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("alt-f12 cmd-4");
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Run));
        assert!(view.dock_focused());
    });
    assert!(v.debug_bounds("dock-empty").is_some());
}

#[gpui::test]
fn shift_escape_hides_the_bottom_dock_from_dock_editor_and_find_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    for region in [FocusRegion::Dock, FocusRegion::Editor, FocusRegion::Find] {
        v.simulate_keystrokes("cmd-4");
        match region {
            FocusRegion::Dock => {}
            FocusRegion::Editor => v.simulate_keystrokes("escape"),
            FocusRegion::Find => v.simulate_keystrokes("cmd-f"),
            FocusRegion::Tree | FocusRegion::Query => unreachable!(),
            FocusRegion::NavigationBar => unreachable!(),
        }
        owner.read_with(&v, |view, _| assert!(view.focus.owns(region)));
        v.simulate_keystrokes("shift-escape");
        owner.read_with(&v, |view, _| {
            assert!(!view.dock.visible_on(crate::state::dock::Side::Bottom));
            assert!(view.focus.owns(if region == FocusRegion::Dock {
                FocusRegion::Editor
            } else {
                region
            }));
        });
    }
}

#[gpui::test]
fn escape_in_a_non_terminal_panel_returns_focus_to_the_editor(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4 escape");
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Run));
        assert!(view.editor_focused());
    });
    v.simulate_keystrokes("cmd-4");
    owner.read_with(&v, |view, _| assert!(view.dock_focused()));
    assert!(v.debug_bounds("dock").is_some());
}

#[gpui::test]
fn dragging_the_handle_resizes_between_the_token_limits(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height, smaller_height) = (1000., 800., 650.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-4");
    let a = ThemeAdapter::new(Appearance::Dark);
    let m = &a.scales.metric;
    let handle = v.debug_bounds("dock-resize-handle").unwrap();
    assert_eq!(handle.size.height, px(m.dock_resize_handle));
    let start = handle.center();
    let top = point(start.x, px(m.titlebar_height));
    let bottom = point(start.x, px(height - 1.));
    let modifiers = Modifiers::default();
    v.simulate_mouse_down(start, MouseButton::Left, modifiers);
    v.simulate_mouse_move(bottom, MouseButton::Left, modifiers);
    v.run_until_parked();
    assert_eq!(
        v.debug_bounds("dock").unwrap().size.height,
        px(m.dock_height_min)
    );
    v.simulate_mouse_move(top, MouseButton::Left, modifiers);
    v.simulate_mouse_up(top, MouseButton::Left, modifiers);
    v.run_until_parked();
    let max_height =
        |viewport| viewport - m.titlebar_height - m.statusbar_height - m.dock_editor_min_height;
    assert_eq!(
        v.debug_bounds("dock").unwrap().size.height,
        px(max_height(height))
    );
    assert_eq!(
        v.debug_bounds("editor-column").unwrap().size.height,
        px(m.dock_editor_min_height)
    );
    v.simulate_resize(size(px(width), px(smaller_height)));
    v.run_until_parked();
    assert_eq!(
        v.debug_bounds("dock").unwrap().size.height,
        px(max_height(smaller_height))
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dock.extent(Side::Bottom),
            max_height(height),
            "window shrink changed the preferred dock height"
        )
    });
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    assert_eq!(
        v.debug_bounds("dock").unwrap().size.height,
        px(max_height(height))
    );
}

#[gpui::test]
fn clicking_the_dock_moves_focus_out_of_the_editor(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4 escape");
    click("dock-panel", &mut v);
    owner.read_with(&v, |view, _| assert!(view.dock_focused()));
    click("dock-tab-terminal", &mut v);
    click("dock-tab-terminal", &mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.dock_focused());
        assert!(view.dock.showing(ToolWindowId::Terminal));
    });
    click("dock-hide", &mut v);
    owner.read_with(&v, |view, _| assert!(view.editor_focused()));
    assert!(v.debug_bounds("dock").is_none());
}

#[gpui::test]
fn stripe_buttons_toggle_their_tool_windows(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-terminal", &mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.dock_focused());
        assert!(view.dock.showing(ToolWindowId::Terminal));
    });
    click("stripe-run", &mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.dock_focused());
        assert!(view.dock.showing(ToolWindowId::Run));
    });
    click("stripe-run", &mut v);
    assert!(v.debug_bounds("dock").is_none());
}

#[gpui::test]
fn a_new_folder_inherits_the_outgoing_layout(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let old = root.join("old");
    let new = root.join("new");
    let support = root.join("support");
    for path in [&old, &new] {
        std::fs::create_dir(path).unwrap();
    }
    let old_file = saved_dock_file(&support, &old);
    tempest_project::TrustStore::load(&support)
        .trust(&old)
        .unwrap();
    cx.update(|app| project_switch::install(support.clone(), &old, |_| {}, app));
    let window = cx.add_window(|window, cx| {
        let view =
            project_switch::build_root(window, cx, old, None, support, Ok(Settings::default()));
        window.activate_window();
        Root::new(view, window, cx)
    });
    cx.run_until_parked();
    let foundation = |v: &mut VisualTestContext| {
        window.root(v).unwrap().read_with(v, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    };
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.simulate_keystrokes("cmd-4");
    let before = foundation(&mut v);
    let layout = v.update(|window, cx| {
        before.update(cx, |view, cx| {
            let a = cx.global::<ThemeAdapter>();
            view.resize_dock(a.scales.metric.dock_height_min, a, window);
            cx.notify();
            view.dock_layout()
        })
    });
    v.run_until_parked();
    before.read_with(&v, |view, _| assert!(view.dock.showing(ToolWindowId::Run)));
    assert!(!old_file.exists());
    v.dispatch_action(project_switch::OpenRecentProject { path: new.clone() });
    v.run_until_parked();
    let after = foundation(&mut v);
    assert_ne!(after, before);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(old_file).unwrap()).unwrap();
    assert_eq!(saved["docks"]["bottom"]["active"], "run");
    after.read_with(&v, |view, _| {
        assert_eq!(view.project_root.as_deref(), Some(new.as_path()));
        assert_eq!(view.dock_layout(), layout);
        assert!(!view.dock_focused());
    });
    assert!(v.debug_bounds("dock").is_some());
}

#[gpui::test]
fn editor_buffer_shortcuts_do_nothing_while_the_dock_is_focused(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    v.simulate_input("alpha ");
    v.simulate_input("beta");
    v.simulate_keystrokes("cmd-z cmd-left shift-right");
    v.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("clipboard".into())));
    let history = |v: &VisualTestContext| {
        owner.read_with(v, |view, _| {
            let history = &view.documents.active().unwrap().history;
            (history.version(), history.can_undo(), history.can_redo())
        })
    };
    let before = state(&owner, &v);
    let before_history = history(&v);
    assert_eq!(before.0, "alpha ");
    assert!(!before.1.is_empty());
    assert!(before_history.1 && before_history.2);
    v.simulate_keystrokes("cmd-4");
    owner.read_with(&v, |view, _| assert!(view.dock_focused()));
    for key in ["cmd-z", "cmd-shift-z", "cmd-x", "cmd-c", "cmd-v", "cmd-a"] {
        // Assert the platform result too, since AppKit would try the menu
        // equivalent if the event propagated past the dispatch tree.
        let result = v.update(|window, app| {
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                app,
            )
        });
        assert!(!result.propagate, "{key}");
        assert_eq!(state(&owner, &v), before, "{key}");
        assert_eq!(history(&v), before_history, "{key}");
    }
    v.update(|_, app| {
        assert_eq!(
            app.read_from_clipboard().unwrap().text().as_deref(),
            Some("clipboard")
        )
    });
    v.simulate_keystrokes("escape cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "alpha beta");
}

#[gpui::test]
fn cmd_1_toggles_the_project_tool_window_on_the_left(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    assert!(v.debug_bounds("dock-left").is_some());
    v.simulate_keystrokes("cmd-1");
    assert!(v.debug_bounds("dock-left").is_none());
    v.simulate_keystrokes("cmd-1");
    assert!(v.debug_bounds("dock-tab-project").is_some());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Project), Side::Left);
        assert!(view.dock.showing(ToolWindowId::Project));
    });
}

#[gpui::test]
fn the_project_window_keeps_its_width_across_a_toggle(cx: &mut TestAppContext) {
    let (_temp, _, mut v) = setup(cx, b"text");
    let width = v.debug_bounds("dock-left").unwrap().size.width;
    let a = ThemeAdapter::new(Appearance::Dark);
    assert_eq!(width, px(a.scales.metric.tree_width_default));
    v.simulate_keystrokes("cmd-1 cmd-1");
    assert_eq!(v.debug_bounds("dock-left").unwrap().size.width, width);
}

#[gpui::test]
fn the_project_window_keeps_tree_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    v.simulate_keystrokes("cmd-1 cmd-1");
    owner.read_with(&v, |view, _| {
        assert!(view.focus.owns(FocusRegion::Tree));
        assert!(!view.dock_focused());
        assert_eq!(view.dock.focused_side(&view.focus), Some(Side::Left));
    });
}

#[gpui::test]
fn shift_escape_hides_the_project_window_from_tree_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    v.simulate_keystrokes("cmd-4");
    click("project-region", &mut v);
    owner.read_with(&v, |view, _| assert!(view.focus.owns(FocusRegion::Tree)));
    v.simulate_keystrokes("shift-escape");
    assert!(v.debug_bounds("dock-left").is_none());
    assert!(v.debug_bounds("dock").is_some());
    owner.read_with(&v, |view, _| assert!(view.editor_focused()));
}

#[gpui::test]
fn the_stripe_spans_the_full_height_beside_the_bottom_dock(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4");
    let stripe = v.debug_bounds("stripe").unwrap();
    let left = v.debug_bounds("dock-left").unwrap();
    let bottom = v.debug_bounds("dock").unwrap();
    let status = v.debug_bounds("statusbar").unwrap();
    assert_eq!(stripe.top(), left.top());
    assert_eq!(stripe.right(), bottom.left());
    assert_eq!(left.bottom(), bottom.top());
    assert_eq!(stripe.bottom(), status.top());
    assert_eq!(bottom.bottom(), status.top());
}

#[gpui::test]
fn npm_scripts_opens_on_the_right_and_run_on_the_bottom(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-npm-scripts", &mut v);
    assert!(v.debug_bounds("dock-right").is_some());
    assert!(v.debug_bounds("dock").is_none());
    v.simulate_keystrokes("cmd-4");
    assert!(v.debug_bounds("dock-right").is_some());
    assert!(v.debug_bounds("dock").is_some());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::NpmScripts), Side::Right);
        assert_eq!(view.dock.side_of(ToolWindowId::Run), Side::Bottom);
        assert!(view.dock.showing(ToolWindowId::NpmScripts));
        assert!(view.tool_window_focused(ToolWindowId::Run));
    });
}

#[gpui::test]
fn the_right_stripe_is_shown_when_its_dock_is_empty(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    let right = v.debug_bounds("stripe-right").unwrap();
    let left = v.debug_bounds("stripe").unwrap();
    assert!(v.debug_bounds("dock-right").is_none());
    assert_eq!(right.top(), left.top());
    assert_eq!(right.bottom(), left.bottom());
    click("stripe-npm-scripts", &mut v);
    assert_eq!(v.debug_bounds("stripe-right").unwrap(), right);
}

#[gpui::test]
fn a_side_tab_strip_lists_only_its_own_windows(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    for button in ["stripe-find", "stripe-commit", "stripe-tests"] {
        assert!(v.debug_bounds(button).is_some(), "{button}");
    }
    v.simulate_keystrokes("cmd-4");
    assert!(v.debug_bounds("dock-tab-npm-scripts").is_none());
    let run = v.debug_bounds("dock-tab-run").unwrap();
    click("stripe-npm-scripts", &mut v);
    let right = v.debug_bounds("dock-right").unwrap();
    let scripts = v.debug_bounds("dock-tab-npm-scripts").unwrap();
    assert!(right.contains(&scripts.center()));
    assert_eq!(v.debug_bounds("dock-tab-run").unwrap(), run);
    assert!(!right.contains(&run.center()));
}

fn open_stripe_menu(target: &'static str, v: &mut VisualTestContext) {
    let at = v.debug_bounds(target).unwrap().center();
    v.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    v.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
}

#[gpui::test]
fn the_stripe_menu_disables_the_current_side(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    open_stripe_menu("stripe-run", &mut v);
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title(), "Move to");
    });
    click("menu-row-0-0", &mut v);
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[1].rows;
        assert!(rows[0].enabled && rows[1].enabled && !rows[2].enabled);
    });
    click("menu-row-1-0", &mut v);
    open_stripe_menu("stripe-run", &mut v);
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[0].title(), "Hide");
    });
    click("menu-row-0-0", &mut v);
    assert!(v.debug_bounds("dock-left").is_none());
}

#[gpui::test]
fn run_moved_to_the_left_still_opens_when_a_script_starts(cx: &mut TestAppContext) {
    let fixture = crate::run_tests::Fixture::new(cx, true);
    fixture.manager("exit 0");
    let owner = fixture.view(cx);
    let mut v = VisualTestContext::from_window(fixture.window.into(), cx);
    open_stripe_menu("stripe-run", &mut v);
    v.simulate_keystrokes("down right enter");
    click("dock-hide-left", &mut v);
    assert!(fixture.start("build", cx).is_some());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Run), Side::Left);
        assert!(view.dock.showing(ToolWindowId::Run));
    });
    assert!(v.debug_bounds("dock").is_none());
}

#[gpui::test]
fn the_project_window_moved_right_keeps_tree_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    open_stripe_menu("stripe-project", &mut v);
    v.simulate_keystrokes("down down right enter");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Project), Side::Right);
        assert!(view.focus.owns(FocusRegion::Tree));
    });
    let project = v.debug_bounds("project-region").unwrap().center();
    assert!(v.debug_bounds("dock-right").unwrap().contains(&project));
}

#[gpui::test]
fn find_moved_to_a_side_hides_its_preview_when_too_narrow(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height) = (1440., 900.);
    v.simulate_resize(size(px(width), px(height)));
    click("stripe-find", &mut v);
    owner.read_with(&v, |view, _| assert!(view.find_window.preview.visible));
    open_stripe_menu("stripe-find", &mut v);
    v.simulate_keystrokes("down down right enter");
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::Find));
        assert_eq!(view.dock.side_of(ToolWindowId::Find), Side::Left);
        assert!(!view.find_window.preview.visible);
    });
}

fn drag_stripe_icon(icon: &'static str, group: &'static str, v: &mut VisualTestContext) {
    let start = v.debug_bounds(icon).unwrap().center();
    let end = v.debug_bounds(group).unwrap().center();
    let modifiers = Modifiers::default();
    let drag_threshold_distance = 4.;
    v.simulate_mouse_down(start, MouseButton::Left, modifiers);
    v.simulate_mouse_move(
        point(start.x + px(drag_threshold_distance), start.y),
        MouseButton::Left,
        modifiers,
    );
    v.run_until_parked();
    v.simulate_mouse_move(end, MouseButton::Left, modifiers);
    v.run_until_parked();
    v.simulate_mouse_up(end, MouseButton::Left, modifiers);
    v.run_until_parked();
}

#[gpui::test]
fn dropping_an_icon_on_the_right_stripe_moves_its_window(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    drag_stripe_icon("stripe-run", "stripe-right-group", &mut v);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Run), Side::Right);
        assert!(view.dock.showing(ToolWindowId::Run));
    });
    let icon = v.debug_bounds("stripe-run").unwrap().center();
    assert!(
        v.debug_bounds("stripe-right-group")
            .unwrap()
            .contains(&icon)
    );
}

#[gpui::test]
fn dropping_an_icon_on_its_own_group_changes_nothing(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    let layout = owner.read_with(&v, |view, _| view.dock_layout());
    drag_stripe_icon("stripe-run", "stripe-bottom-group", &mut v);
    owner.read_with(&v, |view, _| assert_eq!(view.dock_layout(), layout));
}

#[gpui::test]
fn a_click_without_a_drag_still_toggles(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-npm-scripts", &mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::NpmScripts))
    });
    click("stripe-npm-scripts", &mut v);
    assert!(v.debug_bounds("dock-right").is_none());
}

fn drag_side_splitter(id: &'static str, delta_x: f32, v: &mut VisualTestContext) {
    let start = v.debug_bounds(id).unwrap().center();
    let target = point(start.x + px(delta_x), start.y);
    let modifiers = Modifiers::default();
    v.simulate_mouse_down(start, MouseButton::Left, modifiers);
    v.simulate_mouse_move(target, MouseButton::Left, modifiers);
    v.simulate_mouse_up(target, MouseButton::Left, modifiers);
    v.run_until_parked();
}

#[gpui::test]
fn dragging_the_left_splitter_resizes_the_left_dock(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    let (width, height, delta) = (1000., 800., 60.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    let previous = v.debug_bounds("dock-left").unwrap().size.width;
    drag_side_splitter("dock-resize-left", delta, &mut v);
    assert_eq!(
        v.debug_bounds("dock-left").unwrap().size.width,
        previous + px(delta)
    );
}

#[gpui::test]
fn dragging_the_right_splitter_resizes_the_right_dock(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    let (width, height, delta) = (1000., 800., 60.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    click("stripe-npm-scripts", &mut v);
    let previous = v.debug_bounds("dock-right").unwrap().size.width;
    drag_side_splitter("dock-resize-right", -delta, &mut v);
    assert_eq!(
        v.debug_bounds("dock-right").unwrap().size.width,
        previous + px(delta)
    );
}

#[gpui::test]
fn a_side_dock_never_takes_the_editor_minimum_width(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    click("stripe-npm-scripts", &mut v);
    drag_side_splitter("dock-resize-left", width / 2., &mut v);
    let metric = ThemeAdapter::new(Appearance::Dark).scales.metric;
    assert_eq!(
        v.debug_bounds("editor-column").unwrap().size.width,
        px(metric.dock_editor_min_width)
    );
}

#[gpui::test]
fn a_size_from_a_wider_window_is_kept_and_clamped_at_render(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height, narrower, delta) = (1200., 800., 680., 260.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    drag_side_splitter("dock-resize-left", delta, &mut v);
    let preferred = v.debug_bounds("dock-left").unwrap().size.width;
    v.simulate_resize(size(px(narrower), px(height)));
    v.run_until_parked();
    assert!(v.debug_bounds("dock-left").unwrap().size.width < preferred);
    owner.read_with(&v, |view, _| {
        assert_eq!(px(view.dock.extent(Side::Left)), preferred)
    });
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    assert_eq!(v.debug_bounds("dock-left").unwrap().size.width, preferred);
}

#[gpui::test]
fn cmd_shift_quote_maximises_and_restores_the_bottom_dock(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4");
    let original = v.debug_bounds("dock").unwrap();
    v.simulate_keystrokes(r#"cmd-""#);
    owner.read_with(&v, |view, _| assert!(view.dock.maximized()));
    assert!(v.debug_bounds("editor-column").is_none());
    assert!(v.debug_bounds("dock-left").is_none());
    let max = v.debug_bounds("dock").unwrap();
    assert!(max.size.height > original.size.height);
    assert_eq!(max.top(), v.debug_bounds("stripe").unwrap().top());
    assert_eq!(max.bottom(), original.bottom());
    v.simulate_keystrokes(r#"cmd-""#);
    assert_eq!(v.debug_bounds("dock").unwrap(), original);
    assert!(v.debug_bounds("editor-column").is_some());
}

#[gpui::test]
fn the_stripes_stay_visible_while_the_dock_is_maximised(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4");
    let left = v.debug_bounds("stripe").unwrap();
    let right = v.debug_bounds("stripe-right").unwrap();
    click("dock-maximize", &mut v);
    assert!(v.debug_bounds("editor-column").is_none());
    assert_eq!(v.debug_bounds("stripe"), Some(left));
    assert_eq!(v.debug_bounds("stripe-right"), Some(right));
    click("dock-maximize", &mut v);
    assert!(v.debug_bounds("editor-column").is_some());
}

#[gpui::test]
fn hiding_the_dock_clears_maximise(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4");
    click("dock-maximize", &mut v);
    click("dock-hide", &mut v);
    owner.read_with(&v, |view, _| assert!(!view.dock.maximized()));
    assert!(v.debug_bounds("dock").is_none());
    assert!(v.debug_bounds("editor-column").is_some());
}

#[gpui::test]
fn shift_escape_hides_the_focused_side(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    v.simulate_keystrokes("cmd-4");
    click("stripe-npm-scripts", &mut v);
    v.simulate_keystrokes("shift-escape");
    assert!(v.debug_bounds("dock-right").is_none());
    assert!(v.debug_bounds("dock").is_some());
    owner.read_with(&v, |view, _| assert!(view.editor_focused()));
}

fn run_dock_palette_action(title: &str, v: &mut VisualTestContext) {
    v.simulate_keystrokes("cmd-shift-p");
    v.simulate_input(title);
    v.simulate_keystrokes("enter");
    v.update(|window, app| window.simulate_next_frame(app));
    v.run_until_parked();
}

#[gpui::test]
fn hide_all_then_again_restores_the_same_sides(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-npm-scripts", &mut v);
    v.simulate_keystrokes("cmd-4");
    let original = owner.read_with(&v, |view, _| view.dock_layout());
    run_dock_palette_action("Hide All Tool Windows", &mut v);
    for selector in ["dock-left", "dock-right", "dock"] {
        assert!(v.debug_bounds(selector).is_none(), "{selector}");
    }
    run_dock_palette_action("Hide All Tool Windows", &mut v);
    owner.read_with(&v, |view, _| assert_eq!(view.dock_layout(), original));
}

#[gpui::test]
fn jump_to_last_tool_window_refocuses_it(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-npm-scripts", &mut v);
    v.simulate_keystrokes("shift-escape");
    assert!(v.debug_bounds("dock-right").is_none());
    run_dock_palette_action("Jump to Last Tool Window", &mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.tool_window_focused(ToolWindowId::NpmScripts));
        assert_eq!(view.dock.focused_side(&view.focus), Some(Side::Right));
    });
}

#[gpui::test]
fn ctrl_alt_arrows_resize_the_focused_dock(cx: &mut TestAppContext) {
    let (_, mut v) = shell(cx);
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    let step = px(ThemeAdapter::new(Appearance::Dark)
        .scales
        .metric
        .dock_resize_step);
    click("stripe-npm-scripts", &mut v);
    let right = v.debug_bounds("dock-right").unwrap().size.width;
    v.simulate_keystrokes("ctrl-alt-left");
    assert_eq!(
        v.debug_bounds("dock-right").unwrap().size.width,
        right + step
    );
    v.simulate_keystrokes("ctrl-alt-right");
    assert_eq!(v.debug_bounds("dock-right").unwrap().size.width, right);
    v.simulate_keystrokes("cmd-4");
    let bottom = v.debug_bounds("dock").unwrap().size.height;
    v.simulate_keystrokes("ctrl-alt-up");
    assert_eq!(v.debug_bounds("dock").unwrap().size.height, bottom + step);
    v.simulate_keystrokes("ctrl-alt-down");
    assert_eq!(v.debug_bounds("dock").unwrap().size.height, bottom);
}

#[gpui::test]
fn ctrl_alt_arrows_resize_the_project_dock_from_tree_focus(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"text");
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    click("project-region", &mut v);
    owner.read_with(&v, |view, _| assert!(view.focus.owns(FocusRegion::Tree)));
    let original = v.debug_bounds("dock-left").unwrap().size.width;
    let step = px(ThemeAdapter::new(Appearance::Dark)
        .scales
        .metric
        .dock_resize_step);
    v.simulate_keystrokes("ctrl-alt-right");
    assert_eq!(
        v.debug_bounds("dock-left").unwrap().size.width,
        original + step
    );
    v.simulate_keystrokes("ctrl-alt-left");
    assert_eq!(v.debug_bounds("dock-left").unwrap().size.width, original);
}

#[gpui::test]
fn escape_returns_to_the_editor_from_a_side_dock(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    click("stripe-npm-scripts", &mut v);
    v.simulate_keystrokes("escape");
    assert!(v.debug_bounds("dock-right").is_some());
    owner.read_with(&v, |view, _| assert!(view.editor_focused()));
}

fn saved_dock_file(directory: &std::path::Path, project: &std::path::Path) -> std::path::PathBuf {
    let key = tempest_project::path_key(&project.canonicalize().unwrap());
    directory.join("layout/v1").join(format!("{key}.json"))
}

#[test]
fn agent_chat_defaults_to_the_right_and_round_trips_with_a_stable_id() {
    use crate::state::{dock::Docks, dock_layout::LayoutWriter, focus::FocusState};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut docks = Docks::new(248., 304.);
    let defaults = docks.layout(|_| true);
    assert_eq!(docks.side_of(ToolWindowId::AgentChat), Side::Right);
    let (writer, _) = LayoutWriter::load(directory.path(), &root, defaults.clone());
    docks.show(ToolWindowId::AgentChat, &mut FocusState::default(), |_| {
        true
    });
    writer.write(1, &docks.layout(|_| true)).unwrap();

    let raw = std::fs::read(saved_dock_file(directory.path(), &root)).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(saved["docks"]["right"]["active"], "agent-chat");
    let (_, restored) = LayoutWriter::load(directory.path(), &root, defaults);
    let mut restarted = Docks::new(248., 304.);
    restarted.restore(restored.unwrap(), |_| true);
    assert!(restarted.showing(ToolWindowId::AgentChat));
}

fn persisted_shell(
    root: &std::path::Path,
    support: &std::path::Path,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.config_directory = Some(support.to_owned());
        let tree = cx.new(|cx| crate::tree::ProjectTree::new(root.canonicalize().unwrap(), cx));
        view.attach_project(root.to_owned(), tree, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    (owner, VisualTestContext::from_window(window.into(), cx))
}

#[gpui::test]
fn agent_chat_uses_its_default_width_and_restores_a_resize(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
    let (width, height) = (1200., 800.);
    v.simulate_resize(size(px(width), px(height)));
    owner.update_in(&mut v, |view, window, cx| {
        view.show_tool_window(ToolWindowId::AgentChat, window, cx);
    });
    v.run_until_parked();
    let default_width = 420.;
    assert_eq!(
        v.debug_bounds("dock-right").unwrap().size.width,
        px(default_width)
    );

    drag_side_splitter("dock-resize-right", -60., &mut v);
    let resized = v.debug_bounds("dock-right").unwrap().size.width;
    assert!(resized > px(default_width));
    owner.update(&mut v, |view, _| view.flush_dock_layout());

    let mut restart = cx.new_app();
    init(&mut restart);
    let (_, mut v) = persisted_shell(project.path(), support.path(), &mut restart);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    assert_eq!(v.debug_bounds("dock-right").unwrap().size.width, resized);
}

#[gpui::test]
fn project_rows_start_at_the_top_of_the_dock_panel(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("a.ts"), "text").unwrap();
    let (_, mut v) = persisted_shell(project.path(), support.path(), cx);
    let panel = v.debug_bounds("dock-panel-left").unwrap();
    let first = v.debug_bounds("tree-row-0").unwrap();
    let border = v.read(|app| px(app.global::<ThemeAdapter>().scales.border.hairline));
    assert_eq!(
        first.top(),
        panel.top() + border,
        "the tree must start directly below the dock tab without a second header"
    );
}

#[gpui::test]
fn the_layout_returns_after_reopening_the_same_folder(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
    let (width, height) = (1200., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    drag_side_splitter("dock-resize-left", 60., &mut v);
    open_stripe_menu("stripe-run", &mut v);
    v.simulate_keystrokes("down right down enter");
    click("stripe-find", &mut v);
    click("dock-maximize", &mut v);
    let layout = owner.read_with(&v, |view, _| {
        assert!(view.dock.maximized());
        assert_eq!(view.dock.side_of(ToolWindowId::Run), Side::Right);
        view.dock_layout()
    });
    let file = saved_dock_file(support.path(), project.path());
    assert!(!file.exists());
    v.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    v.run_until_parked();
    assert!(file.exists());

    let mut restart = cx.new_app();
    init(&mut restart);
    let (restored, mut v) = persisted_shell(project.path(), support.path(), &mut restart);
    restored.read_with(&v, |view, _| assert_eq!(view.dock_layout(), layout));
    assert!(v.debug_bounds("editor-column").is_none());
}

#[gpui::test]
fn the_first_frame_already_uses_the_saved_layout(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let file = saved_dock_file(support.path(), project.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        br#"{"version":1,"docks":{"left":{"visible":false}}}"#,
    )
    .unwrap();
    let window = cx.add_window(|window, cx| {
        // The saved layout needs only the directory. A live config watcher would
        // wake this test from its native thread.
        let mut view = Foundation::new(window, cx);
        view.config_directory = Some(support.path().into());
        view.open_project(project.path().to_owned(), cx);
        assert!(!view.dock.visible_on(Side::Left));
        view
    });
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    assert!(v.debug_bounds("dock-left").is_none());
}

#[gpui::test]
fn quit_flushes_an_unsaved_layout(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
    v.simulate_keystrokes("cmd-4");
    let expected = owner.read_with(&v, |view, _| view.dock_layout());
    assert!(!saved_dock_file(support.path(), project.path()).exists());
    cx.quit();

    let mut restart = cx.new_app();
    init(&mut restart);
    let (restored, v) = persisted_shell(project.path(), support.path(), &mut restart);
    restored.read_with(&v, |view, _| assert_eq!(view.dock_layout(), expected));
}

#[gpui::test]
fn a_symlinked_root_uses_the_same_layout_file(cx: &mut TestAppContext) {
    init(cx);
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let alias = temp.path().join("alias");
    let support = temp.path().join("support");
    std::fs::create_dir(&project).unwrap();
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    let (owner, mut v) = persisted_shell(&alias, &support, cx);
    v.simulate_keystrokes("cmd-4");
    v.update(|_, app| owner.update(app, |view, _| view.flush_dock_layout()));

    let (restored, v) = persisted_shell(&project, &support, cx);
    restored.read_with(&v, |view, _| assert!(view.dock.showing(ToolWindowId::Run)));
    assert_eq!(
        std::fs::read_dir(support.join("layout/v1"))
            .unwrap()
            .count(),
        1
    );
}

#[gpui::test]
fn resizing_is_debounced_after_release(cx: &mut TestAppContext) {
    init(cx);
    let temp = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let (_, mut v) = persisted_shell(temp.path(), support.path(), cx);
    let (width, height, delta) = (1000., 800., 60.);
    v.simulate_resize(size(px(width), px(height)));
    v.run_until_parked();
    let start = v.debug_bounds("dock-resize-left").unwrap().center();
    let end = point(start.x + px(delta), start.y);
    let modifiers = Modifiers::default();
    v.simulate_mouse_down(start, MouseButton::Left, modifiers);
    v.simulate_mouse_move(end, MouseButton::Left, modifiers);
    let delay = std::time::Duration::from_millis(250);
    v.executor().advance_clock(delay);
    v.run_until_parked();
    let file = saved_dock_file(support.path(), temp.path());
    assert!(!file.exists());
    v.simulate_mouse_up(end, MouseButton::Left, modifiers);
    v.run_until_parked();
    v.executor().advance_clock(delay);
    v.run_until_parked();
    assert!(file.exists());
}

#[gpui::test]
fn two_folders_keep_separate_layouts(cx: &mut TestAppContext) {
    init(cx);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    for (project, shortcut) in [(&first, "cmd-4"), (&second, "cmd-3")] {
        let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
        v.simulate_keystrokes(shortcut);
        v.update(|_, app| owner.update(app, |view, _| view.flush_dock_layout()));
    }

    for (project, expected) in [(&first, ToolWindowId::Run), (&second, ToolWindowId::Find)] {
        let (owner, v) = persisted_shell(project.path(), support.path(), cx);
        owner.read_with(&v, |view, _| assert!(view.dock.showing(expected)));
    }
}

#[gpui::test]
fn a_known_folder_restores_its_own_layout_on_switch(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let old = root.join("old");
    let new = root.join("new");
    let support = root.join("support");
    for project in [&old, &new] {
        std::fs::create_dir(project).unwrap();
        tempest_project::TrustStore::load(&support)
            .trust(project)
            .unwrap();
    }
    let (saved, mut v) = persisted_shell(&new, &support, cx);
    v.simulate_keystrokes("cmd-3");
    v.update(|_, app| saved.update(app, |view, _| view.flush_dock_layout()));

    cx.update(|app| project_switch::install(support.clone(), &old, |_| {}, app));
    let window = cx.add_window(|window, cx| {
        let view = project_switch::build_root(
            window,
            cx,
            old.clone(),
            None,
            support.clone(),
            Ok(Settings::default()),
        );
        window.activate_window();
        Root::new(view, window, cx)
    });
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    v.simulate_keystrokes("cmd-4");
    v.dispatch_action(project_switch::OpenRecentProject { path: new.clone() });
    v.run_until_parked();
    let after = window.root(&mut v).unwrap().read_with(&v, |root, _| {
        root.view().clone().downcast::<Foundation>().unwrap()
    });
    after.read_with(&v, |view, _| {
        assert_eq!(view.project_root.as_deref(), Some(new.as_path()));
        assert!(view.dock.showing(ToolWindowId::Find));
    });
}

#[gpui::test]
fn quick_open_restores_the_editor_from_a_maximized_dock(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let file = project.path().join("one.txt");
    std::fs::write(&file, "one").unwrap();
    let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
    v.simulate_keystrokes("cmd-4");
    click("dock-maximize", &mut v);
    v.dispatch_action(actions::GoToFile);
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some());
        assert!(view.dock.maximized());
    });
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "one");
    assert!(v.debug_bounds("editor-column").is_some());

    click("dock-maximize", &mut v);
    let file = project.path().join("another.txt");
    std::fs::write(&file, "another document").unwrap();
    v.update(|_, app| owner.update(app, |view, cx| view.open_document(file, cx)));
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "another document");
    assert!(v.debug_bounds("editor-column").is_some());
}

#[gpui::test]
fn the_side_dock_hide_control_fits_at_minimum_width_with_many_tabs(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let (width, height) = (1000., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            for id in [
                ToolWindowId::Find,
                ToolWindowId::Run,
                ToolWindowId::Debug,
                ToolWindowId::Services,
                ToolWindowId::NpmScripts,
            ] {
                view.move_tool_window(id, Side::Right, window, cx);
            }
        })
    });
    v.run_until_parked();
    drag_side_splitter("dock-resize-right", width / 2., &mut v);
    let dock = v.debug_bounds("dock-right").unwrap();
    let hide = v.debug_bounds("dock-hide-right").unwrap();
    let metric = ThemeAdapter::new(Appearance::Dark).scales.metric;
    assert_eq!(dock.size.width, px(metric.tree_width_min));
    assert_eq!(hide.size.width, px(metric.toolbar_button_width));
    assert!(hide.right() <= dock.right(), "{hide:?} clips in {dock:?}");
    click("dock-hide-right", &mut v);
    assert!(v.debug_bounds("dock-right").is_none());
}

#[gpui::test]
fn clicking_the_visible_fallback_tab_persists_its_id_on_quit(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let file = saved_dock_file(support.path(), project.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        br#"{"version":1,"docks":{"right":{"visible":true,"active":"future-tool-window"}}}"#,
    )
    .unwrap();
    let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
    owner.read_with(&v, |view, _| {
        assert!(view.dock.showing(ToolWindowId::NpmScripts));
    });
    click("dock-tab-npm-scripts", &mut v);
    cx.quit();

    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(saved["docks"]["right"]["active"], "npm-scripts");
}

#[gpui::test]
fn bookmarks_default_to_the_bottom_stripe_and_open_with_cmd_2(cx: &mut TestAppContext) {
    let (owner, mut v) = shell(cx);
    let bookmark = v.debug_bounds("stripe-bookmarks").unwrap().center();
    let bottom = v.debug_bounds("stripe-bottom-group").unwrap();
    assert!(
        bottom.contains(&bookmark),
        "Bookmarks must be in the lower stripe"
    );
    assert!(v.debug_bounds("dock-tab-bookmarks").is_none());
    v.simulate_keystrokes("cmd-2");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Bookmarks), Side::Bottom);
        assert!(view.dock.showing(ToolWindowId::Bookmarks));
        assert!(view.dock.showing(ToolWindowId::Project));
    });
}

#[gpui::test]
fn crowded_dock_tabs_keep_the_active_label_and_show_inactive_tooltips(cx: &mut TestAppContext) {
    use crate::state::tooltip::Content;

    let (owner, mut v) = shell(cx);
    let (width, height) = (1200., 800.);
    v.simulate_resize(size(px(width), px(height)));
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.move_tool_window(ToolWindowId::NpmScripts, Side::Left, window, cx);
            view.move_tool_window(ToolWindowId::Find, Side::Left, window, cx);
            view.show_tool_window(ToolWindowId::NpmScripts, window, cx);
        });
    });
    v.run_until_parked();
    drag_side_splitter("dock-resize-left", 380., &mut v);
    let active = v.debug_bounds("dock-tab-npm-scripts").unwrap().size.width;
    let inactive = v.debug_bounds("dock-tab-find").unwrap().size.width;

    drag_side_splitter("dock-resize-left", -width / 2., &mut v);
    let narrow_active = v.debug_bounds("dock-tab-npm-scripts").unwrap();
    assert_eq!(narrow_active.size.width, active, "active label lost width");
    assert!(narrow_active.right() <= v.debug_bounds("dock-hide-left").unwrap().left());
    drag_side_splitter("dock-resize-left", 86., &mut v);
    let compact = v.debug_bounds("dock-tab-find").unwrap().size.width;
    assert!(
        compact < inactive,
        "inactive label did not collapse to its icon"
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.tooltips.content_for("dock-tab-find"),
            Some(Content::Text("Find".into()))
        );
    });
    click("dock-tab-find", &mut v);
    assert_eq!(
        v.debug_bounds("dock-tab-find").unwrap().size.width,
        inactive
    );
}

#[gpui::test]
fn saved_bookmarks_stay_in_their_stored_stripe_group(cx: &mut TestAppContext) {
    init(cx);
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let file = saved_dock_file(support.path(), project.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for (moved, side) in [
        (r#"{}"#, Side::Left),
        (r#"{"bookmarks":"left"}"#, Side::Left),
        (r#"{"bookmarks":"right"}"#, Side::Right),
        (r#"{"bookmarks":"bottom"}"#, Side::Bottom),
    ] {
        std::fs::write(&file, format!(r#"{{"version":1,"moved":{moved}}}"#)).unwrap();
        let (owner, mut v) = persisted_shell(project.path(), support.path(), cx);
        v.simulate_keystrokes("cmd-2");
        owner.read_with(&v, |view, _| {
            assert_eq!(view.dock.side_of(ToolWindowId::Bookmarks), side);
            assert!(view.dock.showing(ToolWindowId::Bookmarks));
        });
    }
}
