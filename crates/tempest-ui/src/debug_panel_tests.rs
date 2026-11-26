use gpui::{Modifiers, MouseButton, ScrollStrategy, TestAppContext, VisualTestContext};
use tempest_dap::{
    SessionEvent, SessionId,
    protocol::{Scope, StackFrame, Thread, Variable},
};
use tempfile::TempDir;

use crate::{
    debug_tests::{launch, node_fixture, stopped},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        debug::{DebugCommand, DebugReply},
        scenes::DebugScene,
        theme::Appearance,
        virtual_tree::Key,
    },
    theme_adapter::ThemeAdapter,
};

fn paused(cx: &mut TestAppContext) -> Fixture {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    fixture.view(cx).update(cx, |view, cx| {
        stopped(view, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::Frames {
                ticket,
                thread: 7,
                result: Ok([(1, "start"), (2, "<module>")]
                    .map(|(id, name)| StackFrame {
                        id,
                        name: name.into(),
                        line: 3,
                        column: 1,
                        source: None,
                    })
                    .to_vec()),
            },
            cx,
        );
    });
    cx.run_until_parked();
    fixture
}

fn scopes(view: &mut Foundation, name: &str, cx: &mut gpui::Context<Foundation>) {
    let controller = &view.debug.controller;
    let ticket = controller.ticket(controller.selected_session().unwrap());
    let frame = controller.selected_frame().unwrap();
    view.debug_reply(
        DebugReply::Scopes {
            ticket,
            frame,
            result: Ok(vec![Scope {
                name: name.into(),
                variables_reference: 10,
                expensive: false,
            }]),
        },
        cx,
    );
}

fn variables(view: &mut Foundation, root: Key, count: usize, cx: &mut gpui::Context<Foundation>) {
    let controller = &view.debug.controller;
    let ticket = controller.ticket(controller.selected_session().unwrap());
    let frame = controller.selected_frame().unwrap();
    view.debug_reply(
        DebugReply::Variables {
            ticket,
            frame,
            key: root,
            result: Ok((0..count)
                .map(|i| Variable {
                    name: format!("[{i}]"),
                    value: i.to_string(),
                    type_name: Some("number".into()),
                    variables_reference: 0,
                })
                .collect()),
        },
        cx,
    );
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn selecting_a_frame_changes_the_variables(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    view.update(cx, |view, cx| scopes(view, "Local", cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-variable-0").is_some());
    click(&mut visual, "debug-frame-1");
    view.update(&mut visual, |view, cx| {
        let controller = &view.debug.controller;
        let frame = controller.selected_frame().unwrap();
        assert_eq!(frame.id, 2);
        assert!(controller.variables.is_empty());
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::Scopes { frame: requested, .. }) if *requested == frame));
        scopes(view, "Closure", cx);
        assert_eq!(view.debug.controller.variables.rows()[0].key, ["scope:Closure"]);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-variable-0").is_some());
}

#[gpui::test]
fn the_variables_list_renders_only_the_visible_range(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let root = vec!["scope:Local".into()];
    view.update(cx, |view, cx| scopes(view, "Local", cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-variable-toggle-0");
    view.update(&mut visual, |view, cx| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::Variables { key, reference: 10, .. }) if *key == root));
        variables(view, root, 5_000, cx);
        assert_eq!(view.debug.controller.variables.len(), 5_001);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-variable-1").is_some());
    assert!(visual.debug_bounds("debug-variable-100").is_none());
    assert!(visual.debug_bounds("debug-variable-4999").is_none());
    view.update(&mut visual, |view, cx| {
        view.debug
            .variables_scroll
            .scroll_to_item_strict(4_999, ScrollStrategy::Nearest);
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-variable-4999").is_some());
    assert!(visual.debug_bounds("debug-variable-1").is_none());
}

#[gpui::test]
fn arrow_keys_move_and_expand_in_the_variables_tree(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let root = vec!["scope:Local".into()];
    view.update(cx, |view, cx| scopes(view, "Local", cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-variable-0");
    visual.simulate_keystrokes("right");
    view.update(&mut visual, |view, cx| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::Variables { key, reference: 10, .. }) if *key == root));
        variables(view, root.clone(), 2, cx);
    });
    visual.run_until_parked();
    visual.simulate_keystrokes("right down");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.controller.variables.selected().unwrap(),
            &["scope:Local", "[1]"]
        );
    });
    visual.simulate_keystrokes("up left left");
    view.read_with(&visual, |view, _| {
        let tree = &view.debug.controller.variables;
        assert_eq!(tree.selected(), Some(&root));
        assert_eq!(tree.len(), 1);
    });
}

#[gpui::test]
fn the_thread_selector_shows_only_with_several_stopped_threads(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert!(visual.debug_bounds("debug-threads").is_none());
    let child = SessionId(1);
    view.update(&mut visual, |view, cx| {
        view.debug_inject(
            SessionEvent::ChildStarted {
                session: child,
                parent: SessionId::ROOT,
                name: "Child".into(),
            },
            cx,
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-threads").is_some());
    assert!(visual.debug_bounds("debug-thread-1").is_none());
    view.update(&mut visual, |view, cx| {
        view.debug_inject(SessionEvent::ChildEnded { session: child }, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("debug-threads").is_none());
    view.update(&mut visual, |view, cx| {
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::Threads {
                ticket,
                result: Ok(vec![
                    Thread {
                        id: 7,
                        name: "Main".into(),
                    },
                    Thread {
                        id: 8,
                        name: "Worker".into(),
                    },
                ]),
            },
            cx,
        );
    });
    visual.run_until_parked();
    click(&mut visual, "debug-thread-1");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.controller.active_thread(),
            Some((SessionId::ROOT, 8))
        );
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::StackTrace { thread: 8, .. })
        ));
    });
}

#[gpui::test]
fn the_variables_scene_is_ready_and_paints_in_both_themes(cx: &mut TestAppContext) {
    let kind = DebugScene::Variables;
    for theme in [Appearance::Dark, Appearance::Light] {
        let source = TempDir::new().unwrap();
        let root = source.path().canonicalize().unwrap();
        std::fs::write(
            root.join("server.js"),
            include_str!("../../../fixtures/node-debuggee/app.js"),
        )
        .unwrap();
        let fixture = node_fixture(cx, true);
        let view = fixture.view(cx);
        cx.update(|app| app.set_global(ThemeAdapter::new(theme)));
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        for _ in 0..3 {
            visual.update(|window, app| {
                view.update(app, |view, cx| {
                    if !view.debug_scene_ready(kind) {
                        view.arrange_debug_scene(kind, &root, window, cx);
                    }
                });
            });
            visual.run_until_parked();
        }
        assert!(
            view.read_with(&visual, |view, _| view.debug_scene_ready(kind)),
            "{theme:?}"
        );
        for selector in ["debug-frame-0", "debug-thread-1", "debug-variable-3"] {
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{theme:?} {selector}"
            );
        }
    }
}
