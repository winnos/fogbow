use gpui::{
    Bounds, ClipboardItem, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, size,
};
use tempest_dap::{
    EndReason, EvaluateContext, SessionEvent, SessionId,
    protocol::{EvaluateResult, StackFrame, Variable},
};

use crate::{
    debug_tests::{launch, node_fixture, stopped},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        actions::ActionId,
        debug::{DebugCommand, DebugReply, EvaluatePurpose},
        evaluate::Evaluation,
        scenes::DebugScene,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

fn pause(fixture: &Fixture, cx: &mut TestAppContext) {
    fixture.view(cx).update(cx, |view, cx| {
        stopped(view, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::Frames {
                ticket,
                thread: 7,
                result: Ok([(1, "add"), (2, "<module>")]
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
}

fn paused(cx: &mut TestAppContext) -> Fixture {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    pause(&fixture, cx);
    fixture
}

fn open(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("alt-f8");
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-field").is_some());
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
}

fn mark(owner: &gpui::Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        });
    });
    visual.run_until_parked();
}

fn last_evaluation(view: &Foundation) -> Evaluation {
    let Some(DebugCommand::Evaluate {
        ticket,
        frame,
        purpose,
        ..
    }) = view.debug_commands().last()
    else {
        panic!("expected an Evaluate command");
    };
    Evaluation {
        ticket: *ticket,
        frame: *frame,
        purpose: *purpose,
    }
}

fn reply(
    view: &mut Foundation,
    evaluation: Evaluation,
    result: Result<EvaluateResult, String>,
    cx: &mut gpui::Context<Foundation>,
) {
    view.debug_reply(
        DebugReply::Evaluate {
            ticket: evaluation.ticket,
            frame: evaluation.frame,
            purpose: evaluation.purpose,
            result,
        },
        cx,
    );
}

fn value(result: &str, variables_reference: i64) -> EvaluateResult {
    EvaluateResult {
        result: result.into(),
        type_name: None,
        variables_reference,
    }
}

#[gpui::test]
fn alt_f8_opens_the_evaluate_panel_only_while_stopped(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    {
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.simulate_keystrokes("alt-f8");
        assert!(visual.debug_bounds("evaluate-panel").is_none());
    }
    launch(&fixture, cx);
    owner.update(cx, |view, cx| view.debug_reply(DebugReply::Started, cx));
    cx.run_until_parked();
    {
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.simulate_keystrokes("alt-f8");
        assert!(visual.debug_bounds("evaluate-panel").is_none());
    }
    pause(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    assert!(owner.read_with(&visual, |view, _| view.evaluate_focused()));
}

#[gpui::test]
fn enter_evaluates_in_the_selected_frame_with_the_repl_context(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let frame = owner.update(cx, |view, cx| {
        let commands = view.debug.controller.select_frame(2);
        view.send_debug_commands(commands, cx);
        view.debug.controller.selected_frame().unwrap()
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("a + b");
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::Evaluate {
            frame: current, expression, context: EvaluateContext::Repl, purpose: EvaluatePurpose::Panel(_), ..
        }) if *current == frame && frame.id == 2 && expression == "a + b"));
    });
    visual.simulate_keystrokes("cmd-a");
    visual.simulate_input("draft");
    visual.simulate_keystrokes("up");
    assert_eq!(
        owner.read_with(&visual, |view, _| view.text_target().unwrap().text()),
        "a + b"
    );
    visual.simulate_keystrokes("down");
    assert_eq!(
        owner.read_with(&visual, |view, _| view.text_target().unwrap().text()),
        "draft"
    );
}

fn expand_result(
    owner: &gpui::Entity<Foundation>,
    visual: &mut VisualTestContext,
    evaluation: Evaluation,
) {
    click(visual, "evaluate-toggle-0");
    owner.update(visual, |view, cx| {
        let Some(DebugCommand::EvaluateChildren {
            ticket,
            frame,
            purpose,
            key,
            reference,
        }) = view.debug_commands().last()
        else {
            panic!("expected lazy Variables request");
        };
        assert_eq!(
            (*ticket, *frame, *purpose, *reference),
            (evaluation.ticket, evaluation.frame, evaluation.purpose, 9)
        );
        view.debug_reply(
            DebugReply::EvaluateChildren {
                ticket: *ticket,
                frame: *frame,
                purpose: *purpose,
                key: key.clone(),
                result: Ok(vec![Variable {
                    name: "host".into(),
                    value: "localhost".into(),
                    type_name: Some("string".into()),
                    variables_reference: 0,
                }]),
            },
            cx,
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-1").is_some());
    let commands = owner.read_with(visual, |view, _| view.debug_commands().len());
    click(visual, "evaluate-toggle-0");
    assert!(visual.debug_bounds("evaluate-value-1").is_none());
    click(visual, "evaluate-toggle-0");
    assert!(visual.debug_bounds("evaluate-value-1").is_some());
    assert_eq!(
        owner.read_with(visual, |view, _| view.debug_commands().len()),
        commands
    );
}

#[gpui::test]
fn the_result_tree_expands_lazily(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("config");
    visual.simulate_keystrokes("enter");
    let evaluation = owner.update(&mut visual, |view, cx| {
        let evaluation = last_evaluation(view);
        reply(view, evaluation, Ok(value("{host: 'localhost'}", 9)), cx);
        evaluation
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-1").is_none());
    assert!(matches!(
        owner.read_with(&visual, |view, _| view.debug_commands().last().cloned()),
        Some(DebugCommand::Evaluate { .. })
    ));
    expand_result(&owner, &mut visual, evaluation);
}

#[gpui::test]
fn an_error_result_shows_its_message(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("missing");
    visual.simulate_keystrokes("enter");
    owner.update(&mut visual, |view, cx| {
        reply(
            view,
            last_evaluation(view),
            Err("missing is not defined".into()),
            cx,
        );
        assert_eq!(
            view.debug
                .evaluate_panel
                .result
                .as_ref()
                .unwrap()
                .error
                .as_deref(),
            Some("missing is not defined")
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-error").is_some());
}

#[gpui::test]
fn the_panel_does_not_block_gutter_clicks_or_step_keys(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_keystrokes("f8");
    let gutter = visual.update(|window, app| {
        let view = owner.read(app);
        let (line, area) = view.caret_anchor_rect(0, window, app).unwrap();
        let a = app.global::<ThemeAdapter>();
        let metrics = crate::editor::gutter_metrics(a);
        point(
            length(
                area.x
                    + metrics.pad_left
                    + metrics.marker_lane
                    + a.scales.metric.gutter_breakpoint_size / 2.,
            ),
            length(line.y + line.height / 2.),
        )
    });
    visual.simulate_mouse_down(gutter, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(gutter, MouseButton::Left, Modifiers::default());
    owner.read_with(&visual, |view, _| {
        assert!(
            view.debug_commands()
                .iter()
                .any(|command| matches!(command, DebugCommand::StepOver { .. }))
        );
        assert!(
            !view
                .documents
                .active()
                .unwrap()
                .breakpoints
                .rows()
                .is_empty()
        );
        assert!(view.debug.evaluate_panel.launch.is_some());
    });
}

#[gpui::test]
fn escape_closes_the_panel(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-panel").is_none());
}

#[gpui::test]
fn the_panel_closes_when_the_session_ends(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    owner.update(&mut visual, |view, cx| {
        view.debug_inject(
            SessionEvent::Ended {
                reason: EndReason::Disconnected,
            },
            cx,
        );
        assert!(view.editor_focused());
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-panel").is_none());
}

#[gpui::test]
fn a_stale_evaluate_reply_is_dropped(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("config");
    visual.simulate_keystrokes("enter");
    let earlier = owner.read_with(&visual, |view, _| last_evaluation(view));
    visual.simulate_keystrokes("enter");
    owner.update(&mut visual, |view, cx| {
        let current = last_evaluation(view);
        reply(view, earlier, Ok(value("earlier submission", 0)), cx);
        assert!(view.debug.evaluate_panel.result.as_ref().unwrap().pending);
        for frame in [2, 1] {
            let commands = view.debug.controller.select_frame(frame);
            view.send_debug_commands(commands, cx);
        }
        reply(view, current, Ok(value("earlier frame selection", 0)), cx);
        assert!(view.debug.evaluate_panel.result.is_none());
    });
}

#[gpui::test]
fn the_evaluate_field_shows_telex_marked_text(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    mark(&owner, &mut visual);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let input = view.text_target().unwrap();
            assert_eq!(input.text(), "tiếng");
            assert_eq!(input.buffer.serialize(), "");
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
            assert!(window.painted_quads().iter().any(|quad| quad.background
                == color(a.theme.color.text_primary).into()
                && quad.bounds == expected));
        });
    });
}

#[gpui::test]
fn enter_while_composing_in_the_evaluate_field_commits_the_mark_and_does_not_submit(
    cx: &mut TestAppContext,
) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    mark(&owner, &mut visual);
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert!(input.composition().is_none());
        assert!(
            !view
                .debug_commands()
                .iter()
                .any(|command| matches!(command, DebugCommand::Evaluate { .. }))
        );
    });
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        assert!(matches!(view.debug_commands().last(), Some(DebugCommand::Evaluate { expression, .. }) if expression == "tiếng"));
    });
}

#[gpui::test]
fn escape_while_composing_in_the_evaluate_field_cancels_the_mark_and_keeps_the_panel(
    cx: &mut TestAppContext,
) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("before");
    mark(&owner, &mut visual);
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.text(), "before");
        assert!(input.composition().is_none());
    });
    assert!(visual.debug_bounds("evaluate-panel").is_some());
}

#[gpui::test]
fn paste_and_undo_edit_the_evaluate_field(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("a + b".into())));
    visual.simulate_keystrokes("cmd-v");
    assert_eq!(
        owner.read_with(&visual, |view, _| view.text_target().unwrap().text()),
        "a + b"
    );
    visual.simulate_keystrokes("cmd-z");
    assert!(owner.read_with(&visual, |view, _| {
        view.text_target().unwrap().text().is_empty()
    }));
}

#[gpui::test]
fn evaluate_ime_bounds_follow_the_painted_field(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    mark(&owner, &mut visual);
    let field = visual.debug_bounds("evaluate-field").unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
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
fn typing_in_the_editor_leaves_the_unfocused_evaluate_field_alone(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("expression");
    visual.update(|window, app| owner.update(app, |view, cx| view.focus_editor(window, cx)));
    visual.run_until_parked();
    visual.simulate_input("source edit");
    owner.read_with(&visual, |view, _| {
        assert!(view.text_target().is_none());
        assert_eq!(view.debug.evaluate_panel.input.text(), "expression");
        assert!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
                .contains("source edit")
        );
    });
}

#[gpui::test]
fn the_evaluate_scenes_arrange_and_paint_in_both_themes(cx: &mut TestAppContext) {
    for theme in [Appearance::Dark, Appearance::Light] {
        for (kind, selector) in [
            (DebugScene::Evaluate, "evaluate-value-0"),
            (DebugScene::EvaluateTelex, "evaluate-field"),
            (DebugScene::QuickEvaluate, "diagnostic-hover"),
        ] {
            let source = tempfile::TempDir::new().unwrap();
            let root = source.path().canonicalize().unwrap();
            std::fs::write(root.join("server.js"), "function start() {\n  const port = 3000;\n  const config = { host: 'localhost', retries: 3 };\n  return config.host;\n}\n\nstart();\n").unwrap();
            let fixture = node_fixture(cx, true);
            let owner = fixture.view(cx);
            cx.update(|app| app.set_global(ThemeAdapter::new(theme)));
            let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
            for _ in 0..3 {
                visual.update(|window, app| {
                    owner.update(app, |view, cx| {
                        if !view.debug_scene_ready(kind) {
                            view.arrange_debug_scene(kind, &root, window, cx);
                        }
                    })
                });
                visual.run_until_parked();
            }
            assert!(
                owner.read_with(&visual, |view, _| view.debug_scene_ready(kind)),
                "{theme:?} {kind:?}"
            );
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{theme:?} {kind:?}"
            );
        }
    }
}

fn select_expression(
    owner: &gpui::Entity<Foundation>,
    visual: &mut VisualTestContext,
    expression: &str,
) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
            let start = buffer.serialize().find(expression).unwrap();
            view.focus_editor(window, cx);
            view.select_at(start, false, false, cx);
            view.select_at(start + expression.len(), true, false, cx);
        })
    });
    visual.run_until_parked();
}

#[gpui::test]
fn quick_evaluate_sends_the_selection_with_the_repl_context(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    select_expression(&owner, &mut visual, "a + b");
    visual.simulate_keystrokes("alt-cmd-f8");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(
            matches!(view.debug_commands().last(), Some(DebugCommand::Evaluate {
            purpose: EvaluatePurpose::Quick(_), context: EvaluateContext::Repl, expression, ..
        }) if expression == "a + b")
        );
        assert!(view.diagnostic_hover.caret_anchored());
        let key = view.diagnostic_hover.word().unwrap();
        assert_eq!(
            key.range,
            view.documents.active().unwrap().selections.selections[0].range()
        );
    });
    assert!(visual.debug_bounds("diagnostic-hover").is_some());
}

#[gpui::test]
fn quick_evaluate_is_disabled_without_a_single_line_selection(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let enabled = |visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            ActionId::QuickEvaluate
                .spec()
                .enabled(&view.action_context(), true)
        })
    };
    assert!(!enabled(&visual));
    select_expression(&owner, &mut visual, "a + b;\n  return");
    assert!(!enabled(&visual));
    visual.simulate_keystrokes("alt-cmd-f8");
    assert!(owner.read_with(&visual, |view, _| view.debug.value_hover.is_none()));
    select_expression(&owner, &mut visual, "a + b");
    assert!(enabled(&visual));
    owner.update(&mut visual, continued);
    assert!(!enabled(&visual));
}

#[gpui::test]
fn the_quick_evaluate_card_expands_children(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    select_expression(&owner, &mut visual, "a + b");
    visual.simulate_keystrokes("alt-cmd-f8");
    let evaluation = owner.update(&mut visual, |view, cx| {
        let evaluation = last_evaluation(view);
        reply(view, evaluation, Ok(value("{host: 'localhost'}", 9)), cx);
        evaluation
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-0").is_some());
    assert!(visual.debug_bounds("evaluate-value-1").is_none());
    expand_result(&owner, &mut visual, evaluation);
}

fn continued(view: &mut Foundation, cx: &mut gpui::Context<Foundation>) {
    view.debug_inject(
        SessionEvent::Continued {
            session: SessionId::ROOT,
            thread_id: 7,
            all_threads_continued: true,
        },
        cx,
    );
}

#[gpui::test]
fn resume_dismisses_the_quick_evaluate_card(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    select_expression(&owner, &mut visual, "a + b");
    visual.simulate_keystrokes("alt-cmd-f8");
    let evaluation = owner.update(&mut visual, |view, cx| {
        let evaluation = last_evaluation(view);
        reply(view, evaluation, Ok(value("3", 0)), cx);
        evaluation
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-0").is_some());
    owner.update(&mut visual, |view, cx| {
        continued(view, cx);
        reply(view, evaluation, Ok(value("old", 0)), cx);
        assert!(view.debug.value_hover.is_none());
        assert!(!view.diagnostic_hover.shown());
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("diagnostic-hover").is_none());
}
