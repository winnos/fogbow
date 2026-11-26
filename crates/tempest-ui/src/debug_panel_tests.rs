use gpui::{
    Bounds, ClipboardItem, EntityInputHandler, Modifiers, MouseButton, ScrollStrategy,
    TestAppContext, VisualTestContext, point, size,
};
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
    theme_adapter::{ThemeAdapter, color, length},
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
            watch_revision: None,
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
        view.debug.variables_scroll.scroll_to_item_strict(
            view.debug_variable_list_index(4_999),
            ScrollStrategy::Nearest,
        );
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

fn add_watch(visual: &mut VisualTestContext, expression: &str) {
    click(visual, "debug-watch-add");
    visual.simulate_input(expression);
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
}

fn mark_watch(fixture: &Fixture, visual: &mut VisualTestContext) {
    let view = fixture.view(visual);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        });
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_add_row_opens_the_watch_editor(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    assert!(visual.debug_bounds("debug-watch-editor").is_some());
    view.read_with(&visual, |view, _| {
        assert!(view.watch_editor_focused());
        assert!(view.text_target().unwrap().text().is_empty());
    });
}

#[gpui::test]
fn enter_adds_the_watch_and_evaluates_it(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    add_watch(&mut visual, "a + b");
    view.read_with(&visual, |view, _| {
        let watch = &view.debug.controller.watches()[0];
        assert_eq!(watch.expression, "a + b");
        assert_eq!(view.debug.controller.variables.rows()[0].key, watch.key());
        assert!(view.debug.watch_editor.is_none());
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::Evaluate { expression, context: tempest_dap::EvaluateContext::Watch, .. })
                if expression == "a + b"
        ));
    });
}

#[gpui::test]
fn editing_a_watch_replaces_its_expression(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    add_watch(&mut visual, "a");
    let id = view.read_with(&visual, |view, _| view.debug.controller.watches()[0].id);
    click(&mut visual, "debug-watch-edit-0");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.text_target().unwrap().text(), "a")
    });
    visual.simulate_keystrokes("cmd-a");
    visual.simulate_input("b");
    visual.simulate_keystrokes("enter");
    view.read_with(&visual, |view, _| {
        let watches = view.debug.controller.watches();
        assert_eq!(watches.len(), 1);
        assert_eq!(watches[0].id, id);
        assert_eq!(watches[0].expression, "b");
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::Evaluate { expression, .. }) if expression == "b"
        ));
    });
}

#[gpui::test]
fn delete_removes_the_selected_watch(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    add_watch(&mut visual, "a");
    add_watch(&mut visual, "b");
    visual.simulate_keystrokes("backspace");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let watches = view.debug.controller.watches();
        assert_eq!(watches.len(), 1);
        assert_eq!(watches[0].expression, "a");
    });
    click(&mut visual, "debug-watch-remove-0");
    view.read_with(&visual, |view, _| {
        assert!(view.debug.controller.watches().is_empty())
    });
}

#[gpui::test]
fn the_watch_editor_shows_telex_marked_text(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    mark_watch(&fixture, &mut visual);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            let input = view.text_target().unwrap();
            assert_eq!(input.text(), "tiếng");
            assert_eq!(input.buffer.serialize(), "");
            assert_eq!(input.composition().unwrap().text, "tiếng");
            let marked = view
                .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            let a = cx.global::<ThemeAdapter>();
            let hairline = length(a.scales.border.hairline);
            let underline = Bounds::new(
                point(marked.origin.x, marked.bottom() - hairline),
                size(marked.size.width, hairline),
            );
            let expected = Bounds::from_corners(
                window.pixel_snap_point(underline.origin),
                window.pixel_snap_point(underline.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background == color(a.theme.color.text_primary).into()
                    && quad.bounds == expected
            }));
        });
    });
}

#[gpui::test]
fn enter_while_composing_in_the_watch_editor_commits_the_mark_and_does_not_submit(
    cx: &mut TestAppContext,
) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    mark_watch(&fixture, &mut visual);
    visual.simulate_keystrokes("enter");
    view.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert!(input.composition().is_none());
        assert!(view.debug.controller.watches().is_empty());
    });
    visual.simulate_keystrokes("enter");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug.controller.watches()[0].expression, "tiếng");
    });
}

#[gpui::test]
fn escape_while_composing_in_the_watch_editor_cancels_the_mark_only(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    visual.simulate_input("before");
    mark_watch(&fixture, &mut visual);
    visual.simulate_keystrokes("escape");
    view.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.text(), "before");
        assert!(input.composition().is_none());
    });
    visual.simulate_keystrokes("escape");
    view.read_with(&visual, |view, _| {
        assert!(view.debug.watch_editor.is_none())
    });
}

#[gpui::test]
fn paste_and_undo_edit_the_focused_watch_field(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    visual.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("a + b".into())));
    visual.simulate_keystrokes("cmd-v");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.text_target().unwrap().text(), "a + b")
    });
    visual.simulate_keystrokes("cmd-z");
    view.read_with(&visual, |view, _| {
        assert!(view.text_target().unwrap().text().is_empty())
    });
}

#[gpui::test]
fn watch_editor_ime_bounds_follow_the_painted_field(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    mark_watch(&fixture, &mut visual);
    let field = visual.debug_bounds("debug-watch-editor").unwrap();
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            let rect = view
                .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            assert!(field.contains(&rect.origin) && field.contains(&rect.bottom_right()));
            assert_eq!(
                view.character_index_for_point(rect.bottom_right(), window, cx),
                Some(5)
            );
        });
    });
}

#[gpui::test]
fn typing_in_the_editor_leaves_the_unfocused_watch_field_alone(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    click(&mut visual, "debug-watch-add");
    visual.simulate_input("watch draft");
    visual.update(|window, app| {
        view.update(app, |view, cx| view.focus_editor(window, cx));
    });
    visual.run_until_parked();
    let text = |view: &Foundation| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
    };
    let before = view.read_with(&visual, |view, _| text(view));
    visual.simulate_input("source edit");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.watch_editor.as_ref().unwrap().input.text(),
            "watch draft"
        );
        assert!(view.text_target().is_none());
        assert_eq!(text(view).len(), before.len() + "source edit".len());
        assert!(text(view).contains("source edit"));
    });
}

#[gpui::test]
fn the_watch_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    for theme in [Appearance::Dark, Appearance::Light] {
        for kind in [DebugScene::Watches, DebugScene::WatchTelex] {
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
                "{theme:?} {kind:?}"
            );
            assert!(visual.debug_bounds("debug-variable-2").is_some());
            let selector = if kind == DebugScene::WatchTelex {
                "debug-watch-editor"
            } else {
                "debug-watch-add"
            };
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{theme:?} {kind:?}"
            );
        }
    }
}
