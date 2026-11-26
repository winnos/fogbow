use gpui::{
    Bounds, ClipboardItem, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, size,
};
use tempest_dap::{
    EndReason, EvaluateContext, SessionEvent, SessionId,
    protocol::{EvaluateResult, Source, StackFrame, Variable},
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
        let source = Source {
            name: Some("app.js".into()),
            path: Some(fixture.project.join("app.js").to_str().unwrap().into()),
        };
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
                        source: Some(source.clone()),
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
            (DebugScene::HoverValue, "diagnostic-hover"),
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

fn point_hover_word(
    owner: &gpui::Entity<Foundation>,
    visual: &mut VisualTestContext,
    word: &str,
    elapsed: bool,
) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
            let start = buffer.serialize().find(word).expect("word in fixture");
            let span =
                buffer.byte_to_utf16_offset(start)..buffer.byte_to_utf16_offset(start + word.len());
            let bounds = view
                .input_range_bounds(span, view.input.bounds.unwrap().1, window, cx)
                .unwrap();
            assert!(view.hover_word_at(bounds.center(), window, cx).is_some());
            view.hover_at(bounds.center(), window, cx);
            if elapsed {
                let motion = &cx.global::<ThemeAdapter>().scales.motion;
                let delay = motion.hover_card_delay_ms as u64;
                view.diagnostic_hover.tick(
                    view.input.epoch.elapsed().as_millis() as u64 + delay,
                    delay,
                    motion.hover_ms as u64,
                );
            }
            view.sync_hover(window, cx);
            cx.notify();
        })
    });
}

fn evaluate_count(view: &Foundation) -> usize {
    view.debug_commands()
        .iter()
        .filter(|command| matches!(command, DebugCommand::Evaluate { .. }))
        .count()
}

#[gpui::test]
fn hover_while_stopped_evaluates_the_member_chain_with_the_hover_context(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "log", false);
    assert_eq!(owner.read_with(&visual, |view, _| evaluate_count(view)), 0);
    point_hover_word(&owner, &mut visual, "log", true);
    point_hover_word(&owner, &mut visual, "log", true);
    owner.read_with(&visual, |view, _| {
        assert_eq!(evaluate_count(view), 1);
        assert!(
            matches!(view.debug_commands().last(), Some(DebugCommand::Evaluate {
            purpose: EvaluatePurpose::Hover(_),
            context: EvaluateContext::Hover,
            expression,
            frame,
            ..
        }) if expression == "console.log" && Some(*frame) == view.debug.controller.selected_frame())
        );
    });
}

#[gpui::test]
fn paused_hover_evaluates_without_a_language_server(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let session = owner.update(cx, |view, _| {
        view.lsp_attached.clear();
        view.take_language_server_for_shutdown()
    });
    if let Some(session) = session {
        crate::state::lsp::tests::runtime().block_on(session.shutdown());
    }
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    owner.update(&mut visual, |view, cx| {
        assert!(view.lsp_session.is_none() && view.lsp_attached.is_empty());
        reply(view, last_evaluation(view), Ok(value("3", 0)), cx);
        assert!(view.visible_value_hover().is_some());
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-0").is_some());
}

#[gpui::test]
fn paused_hover_honours_hover_enabled(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    owner.update(&mut visual, |view, _| view.settings.hover_enabled = false);
    point_hover_word(&owner, &mut visual, "sum", true);
    owner.read_with(&visual, |view, _| {
        assert_eq!(evaluate_count(view), 0);
        assert!(view.debug.value_hover.is_none());
    });
}

#[gpui::test]
fn a_hover_error_falls_back_to_the_language_hover(cx: &mut TestAppContext) {
    use crate::state::lsp::{
        Event, Session,
        tests::{Fixture as LspFixture, runtime},
    };
    use std::time::{Duration, Instant};

    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let lsp = LspFixture::new(false);
    let source = std::fs::read_to_string(&lsp.server).unwrap()
        .replace("capabilities={}", "capabilities={'hoverProvider':True}")
        .replace("    if method == 'shutdown':", r#"    if method == 'textDocument/hover':
        send(dict(id=message['id'], result=dict(contents=dict(kind='markdown',value='Symbol documentation'))))
    if method == 'shutdown':"#);
    std::fs::write(&lsp.server, source).unwrap();
    let rt = runtime();
    let (session, mut events) =
        Session::start(fixture.project.clone(), true, lsp.environment.clone());
    let ready = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let event = events.recv().await.expect("language server event");
                if matches!(&event, Event::State { connection: Some(connection), .. } if connection.capabilities.hover) {
                    break event;
                }
            }
        }).await.expect("language server is ready")
    });
    let previous = owner.update(cx, |view, cx| {
        view.lsp_epoch += 1;
        view.lsp_attached.clear();
        view.lsp_status.update(&ready);
        let previous = view.lsp_session.replace(session);
        view.sync_language_server(cx);
        previous
    });
    if let Some(previous) = previous {
        rt.block_on(previous.shutdown());
    }
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert!(
                view.lsp_attached
                    .contains_key(&view.documents.active.unwrap())
            );
            assert!(view.hover_documentation.requested.is_none());
            reply(view, last_evaluation(view), Err("unavailable".into()), cx);
            view.sync_hover(window, cx);
            assert!(view.visible_value_hover().is_none());
            assert_eq!(
                view.hover_documentation.requested.as_ref(),
                view.diagnostic_hover.word()
            );
            assert_eq!(evaluate_count(view), 1);
        });
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    let got_documentation = loop {
        visual.run_until_parked();
        if owner.read_with(&visual, |view, _| {
            view.hover_documentation.documentation.is_some()
        }) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::yield_now();
    };
    let session = owner.update(&mut visual, |view, _| {
        view.take_language_server_for_shutdown().unwrap()
    });
    rt.block_on(session.shutdown());
    assert!(
        got_documentation,
        "the fallback answer should reach the shared hover"
    );
    assert_eq!(
        lsp.messages()
            .iter()
            .filter(|message| message["method"] == "textDocument/hover")
            .count(),
        1
    );
    assert!(visual.debug_bounds("diagnostic-hover").is_some());
}

#[gpui::test]
fn a_stale_hover_ticket_or_generation_is_dropped(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    let earlier = owner.read_with(&visual, |view, _| last_evaluation(view));
    point_hover_word(&owner, &mut visual, "log", true);
    point_hover_word(&owner, &mut visual, "sum", true);
    let previous_stop = owner.update(&mut visual, |view, cx| {
        let current = last_evaluation(view);
        assert_ne!(earlier.purpose, current.purpose);
        reply(view, earlier, Ok(value("old pointer", 0)), cx);
        assert!(view.debug.value_hover.as_ref().unwrap().result.pending);
        continued(view, cx);
        current
    });
    pause(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    owner.update(&mut visual, |view, cx| {
        let current = last_evaluation(view);
        assert_ne!(previous_stop.ticket, current.ticket);
        reply(view, previous_stop, Ok(value("old stop", 0)), cx);
        assert!(view.debug.value_hover.as_ref().unwrap().result.pending);
        reply(view, current, Ok(value("current", 0)), cx);
        assert_eq!(
            view.visible_value_hover()
                .unwrap()
                .tree
                .get(&vec!["sum".into()])
                .unwrap()
                .value,
            "current"
        );
    });
}

#[gpui::test]
fn resume_dismisses_the_value_card(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    owner.update(&mut visual, |view, cx| {
        reply(view, last_evaluation(view), Ok(value("3", 0)), cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-0").is_some());
    owner.update(&mut visual, continued);
    visual.run_until_parked();
    assert!(visual.debug_bounds("evaluate-value-0").is_none());
    assert!(owner.read_with(&visual, |view, _| view.debug.value_hover.is_none()));
}

#[gpui::test]
fn hover_while_running_never_evaluates(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    owner.update(&mut visual, continued);
    point_hover_word(&owner, &mut visual, "sum", true);
    assert_eq!(owner.read_with(&visual, |view, _| evaluate_count(view)), 0);
}

#[test]
fn real_js_debug_hover_context_returns_a_value_without_resuming() {
    use std::{
        ffi::OsStr,
        time::{Duration, Instant},
    };
    use tempest_dap::{
        JS_DEBUG_ENV, LaunchConfig, LaunchTarget, Session, locate, protocol::SourceBreakpoint,
    };

    const NAME: &str = "real_js_debug_hover_context_returns_a_value_without_resuming";
    let support = tempfile::tempdir().unwrap();
    let adapter = match locate(
        None,
        std::env::var_os(JS_DEBUG_ENV).as_deref(),
        support.path(),
    ) {
        Ok(adapter) => adapter,
        Err(error) => {
            eprintln!("skipped: {NAME}: {error}");
            return;
        }
    };
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if tempest_process::find_executable_in(OsStr::new("node"), &path, &root).is_none() {
        eprintln!("skipped: {NAME}: node is unavailable on PATH");
        return;
    }
    let source = include_str!("../../../fixtures/node-debuggee/app.js");
    let line = source
        .lines()
        .position(|line| line.trim() == "return sum;")
        .unwrap() as u32
        + 1;
    let program = root.join("app.js");
    std::fs::write(&program, source).unwrap();
    let mut trust = tempest_project::TrustStore::load(support.path());
    trust.trust(&root).unwrap();
    let (session, events) = Session::launch(
        &adapter,
        LaunchConfig {
            project_root: &root,
            target: LaunchTarget::Program(&program),
            args: &[],
            cwd: &root,
            stop_on_entry: false,
            path_env: &path,
            breakpoints: vec![(
                program.clone(),
                vec![SourceBreakpoint {
                    line,
                    condition: None,
                    log_message: None,
                }],
            )],
        },
        &trust,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let (stopped_session, thread) = loop {
        match events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            SessionEvent::Stopped {
                session,
                thread_id: Some(thread),
                reason,
                ..
            } if reason == "breakpoint" => break (session, thread),
            SessionEvent::Ended { reason } => {
                panic!("session ended before the breakpoint: {reason:?}")
            }
            _ => {}
        }
    };
    let timeout = Duration::from_secs(10);
    let frames = session
        .stack_trace(stopped_session, thread)
        .wait(timeout)
        .unwrap();
    let frame = frames.first().unwrap();
    assert_eq!(frame.name.rsplit('.').next(), Some("add"));
    assert_eq!(frame.line, line);
    let result = session
        .evaluate_in(
            stopped_session,
            Some(frame.id),
            "sum",
            EvaluateContext::Hover,
        )
        .wait(timeout);
    let still_paused = session.stack_trace(stopped_session, thread).wait(timeout);
    let remained_stopped = events.try_iter().all(|event| {
        !matches!(
            event,
            SessionEvent::Continued { .. } | SessionEvent::Ended { .. }
        )
    });
    session.disconnect().unwrap();
    assert_eq!(result.unwrap().result, "0");
    let still_paused = still_paused.unwrap();
    assert_eq!(
        still_paused.first().map(|frame| (frame.id, frame.line)),
        Some((frame.id, line))
    );
    assert!(remained_stopped);
}

#[gpui::test]
fn the_panel_history_keeps_one_trimmed_copy_of_a_repeated_expression(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    for expression in ["a + b", "  a + b  ", "c", "a + b", "   "] {
        visual.simulate_keystrokes("cmd-a");
        visual.simulate_input(expression);
        visual.simulate_keystrokes("enter");
    }
    owner.read_with(&visual, |view, _| {
        let submitted = view
            .debug_commands()
            .iter()
            .filter_map(|command| match command {
                DebugCommand::Evaluate {
                    purpose: EvaluatePurpose::Panel(_),
                    expression,
                    ..
                } => Some(expression.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(submitted, ["a + b", "a + b", "c", "a + b"]);
    });
    let text = |visual: &mut VisualTestContext| {
        owner.read_with(visual, |view, _| view.text_target().unwrap().text())
    };
    for expected in ["a + b", "c", "c"] {
        visual.simulate_keystrokes("up");
        assert_eq!(text(&mut visual), expected);
    }
    visual.simulate_keystrokes("down");
    assert_eq!(text(&mut visual), "a + b");
    visual.simulate_keystrokes("down");
    assert_eq!(text(&mut visual), "   ");
}

#[gpui::test]
fn an_evaluate_reply_from_before_a_restart_is_dropped(cx: &mut TestAppContext) {
    let fixture = paused(cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("total");
    visual.simulate_keystrokes("enter");
    let before = owner.update(&mut visual, |view, cx| {
        let before = last_evaluation(view);
        view.debug_act(crate::state::debug::DebugAction::Restart);
        view.debug_inject(
            SessionEvent::Ended {
                reason: EndReason::Disconnected,
            },
            cx,
        );
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::Launch(_))
        ));
        before
    });
    pause(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&mut visual);
    visual.simulate_input("total");
    visual.simulate_keystrokes("enter");
    owner.update(&mut visual, |view, cx| {
        let current = last_evaluation(view);
        assert_ne!(before.ticket.launch, current.ticket.launch);
        reply(view, before, Ok(value("previous launch", 0)), cx);
        assert!(view.debug.evaluate_panel.result.as_ref().unwrap().pending);
        reply(view, current, Ok(value("current launch", 0)), cx);
        let result = view.debug.evaluate_panel.result.as_ref().unwrap();
        assert!(!result.pending);
        assert_eq!(
            result.tree.get(&vec!["total".into()]).unwrap().value,
            "current launch"
        );
    });
}

#[gpui::test]
fn hover_while_starting_or_ending_never_evaluates(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    point_hover_word(&owner, &mut visual, "sum", true);
    assert_eq!(owner.read_with(&visual, |view, _| evaluate_count(view)), 0);
    pause(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    owner.update(&mut visual, |view, _| {
        view.debug_act(crate::state::debug::DebugAction::Stop)
    });
    point_hover_word(&owner, &mut visual, "sum", true);
    owner.read_with(&visual, |view, _| {
        assert_eq!(evaluate_count(view), 0);
        assert!(view.debug.value_hover.is_none());
    });
}
