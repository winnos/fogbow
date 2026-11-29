use gpui::{Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};
use tempest_dap::{
    EndReason, MAX_OUTPUT_ENTRIES, OutputCategory, SessionEvent, SessionId,
    protocol::{StackFrame, Variable},
};
use tempest_text::SelectionSet;

use crate::{
    debug_tests::{launch, node_fixture, stopped},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        debug::{DebugCommand, DebugReply, EvaluatePurpose},
        debug_console::RowView,
        run_configs::Selection,
        scenes::{DebugScene, Step, find},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, length},
};

fn setup(cx: &mut TestAppContext, live: bool) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = node_fixture(cx, true);
    let view = fixture.view(cx);
    if live {
        launch(&fixture, cx);
        view.update(cx, |view, cx| view.debug_reply(DebugReply::Started, cx));
    } else {
        cx.simulate_keystrokes(fixture.window.into(), "cmd-5");
    }
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    paint(&mut visual);
    click(&mut visual, "debug-tab-console");
    (fixture, view, visual)
}

fn paint(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_click(position, Modifiers::default());
    paint(visual);
}

fn scroll(visual: &mut VisualTestContext, x: f32, y: f32) {
    let position = visual.debug_bounds("debug-console").unwrap().center();
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(length(x), length(y))),
        ..Default::default()
    });
    paint(visual);
}

fn output(category: OutputCategory, text: &str, reference: i64) -> SessionEvent {
    SessionEvent::Output {
        session: SessionId::ROOT,
        category,
        text: text.into(),
        source: None,
        line: None,
        variables_reference: reference,
    }
}

fn emit(view: &Entity<Foundation>, visual: &mut VisualTestContext, event: SessionEvent) {
    view.update(visual, |view, cx| view.debug_inject(event, cx));
    paint(visual);
}

fn object(view: &Entity<Foundation>, visual: &mut VisualTestContext, reference: i64) -> u64 {
    emit(view, visual, output(OutputCategory::Console, "", reference));
    view.read_with(visual, |view, _| {
        let Some(DebugCommand::ConsoleVariables {
            entry,
            reference: actual,
            ..
        }) = view.debug_commands().last()
        else {
            panic!("expected an object request");
        };
        assert_eq!(*actual, reference);
        *entry
    })
}

fn reply(view: &Entity<Foundation>, visual: &mut VisualTestContext, reply: DebugReply) {
    view.update(visual, |view, cx| view.debug_reply(reply, cx));
    paint(visual);
}

fn variable(name: &str, value: &str, reference: i64) -> Variable {
    Variable {
        name: name.into(),
        value: value.into(),
        type_name: None,
        variables_reference: reference,
    }
}

fn fill_object(
    view: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    entry: u64,
    child: Variable,
) {
    reply(
        view,
        visual,
        DebugReply::ConsoleVariables {
            entry,
            result: Ok(vec![child]),
        },
    );
}

#[gpui::test]
fn the_console_paints_output_and_object_rows_in_both_themes(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "stdout\n", 0),
    );
    let entry = object(&view, &mut visual, 10);
    fill_object(&view, &mut visual, entry, variable("arg0", "Object", 20));
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        paint(&mut visual);
        let output = visual.debug_bounds("debug-console-row-0").unwrap();
        let object = visual.debug_bounds("debug-console-row-1").unwrap();
        assert_eq!(output.size.height, object.size.height);
        let chevron = visual.debug_bounds("debug-console-toggle-1").unwrap();
        assert!(object.contains(&chevron.center()));
    }
}

#[gpui::test]
fn console_rows_render_only_the_visible_range(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    let before = view.read_with(&visual, |view, _| view.debug.console_rows_built.get());
    emit(
        &view,
        &mut visual,
        output(
            OutputCategory::Stdout,
            &"line\n".repeat(MAX_OUTPUT_ENTRIES),
            0,
        ),
    );
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug.controller.console().len(), MAX_OUTPUT_ENTRIES);
        let built = view.debug.console_rows_built.get() - before;
        assert!((1..100).contains(&built), "built {built} rows");
    });
    assert!(visual.debug_bounds("debug-console-row-9999").is_some());
    assert!(visual.debug_bounds("debug-console-row-0").is_none());
}

#[gpui::test]
fn clicking_a_chevron_requests_children_once_and_shows_them(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    let entry = object(&view, &mut visual, 10);
    fill_object(&view, &mut visual, entry, variable("arg0", "Object", 20));
    click(&mut visual, "debug-console-toggle-0");
    click(&mut visual, "debug-console-toggle-0");
    click(&mut visual, "debug-console-toggle-0");
    let request = view.read_with(&visual, |view, _| {
        let commands: Vec<_> = view
            .debug_commands()
            .iter()
            .filter(|command| matches!(command, DebugCommand::EvaluateChildren { .. }))
            .collect();
        let [
            DebugCommand::EvaluateChildren {
                ticket,
                frame,
                purpose,
                key,
                reference: 20,
            },
        ] = commands.as_slice()
        else {
            panic!("expected one children request, got {commands:?}");
        };
        assert_eq!(*purpose, EvaluatePurpose::Console(entry));
        DebugReply::EvaluateChildren {
            ticket: *ticket,
            frame: *frame,
            purpose: *purpose,
            key: key.clone(),
            result: Ok(vec![variable("answer", "42", 0)]),
        }
    });
    reply(&view, &mut visual, request);
    assert!(visual.debug_bounds("debug-console-row-1").is_some());
    view.read_with(&visual, |view, _| {
        assert!(matches!(
            view.debug.controller.console_row(1),
            Some(RowView::Value {
                name: Some("answer"),
                value: "42",
                depth: 1,
                ..
            })
        ));
    });
}

#[gpui::test]
fn console_log_object_rows_appear_after_the_container_reply(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    let entry = object(&view, &mut visual, 10);
    assert!(visual.debug_bounds("debug-console-pending").is_some());
    assert!(visual.debug_bounds("debug-console-toggle-0").is_none());
    fill_object(&view, &mut visual, entry, variable("arg0", "Object", 20));
    assert!(visual.debug_bounds("debug-console-pending").is_none());
    assert!(visual.debug_bounds("debug-console-toggle-0").is_some());
}

#[gpui::test]
fn the_console_stays_pinned_to_the_bottom_while_output_streams(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, &"line\n".repeat(200), 0),
    );
    let base = view.read_with(&visual, |view, _| {
        view.debug.console_scroll.0.borrow().base_handle.clone()
    });
    assert!(base.max_offset().y > length(0.));
    assert_eq!(base.offset().y, -base.max_offset().y);
    let first_offset = base.offset().y;
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "next\n", 0),
    );
    assert!(visual.debug_bounds("debug-console-row-200").is_some());
    assert_eq!(base.offset().y, -base.max_offset().y);
    assert!(base.offset().y < first_offset);
}

#[gpui::test]
fn scrolling_up_keeps_the_position_when_output_arrives(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, &"line\n".repeat(200), 0),
    );
    let base = view.read_with(&visual, |view, _| {
        view.debug.console_scroll.0.borrow().base_handle.clone()
    });
    let bottom = base.offset().y;
    scroll(&mut visual, 0., 140.);
    let scrolled_up = base.offset().y;
    assert!(scrolled_up > bottom);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "next\n", 0),
    );
    assert_eq!(base.offset().y, scrolled_up);
    assert!(visual.debug_bounds("debug-console-row-200").is_none());
}

#[gpui::test]
fn a_long_line_does_not_wrap_and_the_list_scrolls_horizontally(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(
            OutputCategory::Stdout,
            &format!("{}\nshort\n", "x".repeat(500)),
            0,
        ),
    );
    let long = visual.debug_bounds("debug-console-row-0").unwrap();
    let short = visual.debug_bounds("debug-console-row-1").unwrap();
    assert_eq!(long.size.height, short.size.height);
    assert_eq!(short.origin.y, long.bottom());
    let base = view.read_with(&visual, |view, _| {
        view.debug.console_scroll.0.borrow().base_handle.clone()
    });
    assert!(base.max_offset().x > length(0.));
    scroll(&mut visual, -80., 0.);
    assert_eq!(base.offset().x, length(-80.));
    assert_eq!(base.offset().y, length(0.));
}

#[gpui::test]
fn stderr_rows_carry_the_stderr_selector(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "stdout\n", 0),
    );
    assert!(visual.debug_bounds("debug-console-stderr-0").is_none());
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stderr, "stderr\n", 0),
    );
    assert!(visual.debug_bounds("debug-console-stderr-1").is_some());
}

#[gpui::test]
fn the_console_shows_the_empty_panel_when_idle_with_no_output(cx: &mut TestAppContext) {
    let (_fixture, _view, mut visual) = setup(cx, false);
    assert!(visual.debug_bounds("dock-empty").is_some());
    assert!(visual.debug_bounds("debug-console-input").is_some());
}

#[gpui::test]
fn a_live_empty_console_shows_the_empty_hint(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    assert!(visual.debug_bounds("debug-console-empty").is_some());
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "one\n", 0),
    );
    assert!(visual.debug_bounds("debug-console-empty").is_none());
}

#[gpui::test]
fn clicking_a_console_value_selects_its_full_row(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    let entry = object(&view, &mut visual, 10);
    fill_object(&view, &mut visual, entry, variable("arg0", "Object", 20));
    let list = visual.debug_bounds("debug-console").unwrap();
    let row = visual.debug_bounds("debug-console-row-0").unwrap();
    assert_eq!(row.size.width, list.size.width);
    visual.simulate_click(
        point(row.right() - length(2.), row.center().y),
        Modifiers::default(),
    );
    paint(&mut visual);
    view.read_with(&visual, |view, _| {
        let Some(RowView::Value { seq, key, .. }) = view.debug.controller.console_row(0) else {
            panic!("expected an object row");
        };
        assert_eq!(
            view.debug.console_selected.as_ref(),
            Some(&(seq, key.clone()))
        );
        assert_eq!(
            view.debug_commands().len(),
            2,
            "row selection sends no variables request"
        );
    });
}

#[gpui::test]
fn a_chevron_click_after_eviction_toggles_the_painted_node(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        output(OutputCategory::Stdout, "evict me\n", 0),
    );
    let first = object(&view, &mut visual, 10);
    fill_object(&view, &mut visual, first, variable("arg0", "First", 20));
    let second = object(&view, &mut visual, 11);
    fill_object(&view, &mut visual, second, variable("arg0", "Second", 30));
    emit(
        &view,
        &mut visual,
        output(
            OutputCategory::Stdout,
            &"line\n".repeat(MAX_OUTPUT_ENTRIES - 3),
            0,
        ),
    );
    scroll(&mut visual, 0., 1_000_000.);
    let position = visual
        .debug_bounds("debug-console-toggle-1")
        .unwrap()
        .center();
    visual.simulate_mouse_down(position, gpui::MouseButton::Left, Modifiers::default());
    view.update(&mut visual, |view, _| {
        // Advance state between painting the hit target and dispatching its click.
        assert!(
            view.debug
                .controller
                .event(&output(OutputCategory::Stdout, "next\n", 0))
                .is_empty()
        );
        assert!(matches!(
            view.debug.controller.console_row(1),
            Some(RowView::Value { seq, .. }) if seq == second
        ));
    });
    visual.simulate_mouse_up(position, gpui::MouseButton::Left, Modifiers::default());
    view.read_with(&visual, |view, _| {
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::EvaluateChildren {
                purpose: EvaluatePurpose::Console(seq), reference: 20, ..
            }) if *seq == first
        ));
    });
}

fn running_input(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let (fixture, view, mut visual) = setup(cx, true);
    emit(
        &view,
        &mut visual,
        SessionEvent::Thread {
            session: SessionId::ROOT,
            thread_id: 7,
            started: true,
        },
    );
    click(&mut visual, "debug-console-input");
    assert!(view.read_with(&visual, |view, _| view.debug_console_focused()));
    (fixture, view, visual)
}

fn completion_input(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let (fixture, view, mut visual) = running_input(cx);
    emit(
        &view,
        &mut visual,
        SessionEvent::Capabilities {
            session: SessionId::ROOT,
            capabilities: tempest_dap::protocol::Capabilities {
                completions: true,
                ..Default::default()
            },
        },
    );
    (fixture, view, visual)
}

fn completion_request(view: &Entity<Foundation>, visual: &VisualTestContext) -> u64 {
    view.read_with(visual, |view, _| {
        let Some(DebugCommand::Completions {
            request,
            text,
            caret,
            frame: None,
            ..
        }) = view.debug_commands().last()
        else {
            panic!("expected a running console completion request");
        };
        assert_eq!(text, &view.debug.console_input.input.text());
        assert_eq!(
            *caret,
            view.debug.console_input.input.selections.selections[0].head
        );
        *request
    })
}

fn completion_reply(request: u64) -> DebugReply {
    DebugReply::Completions {
        request,
        result: Ok(["alpha", "atom", "tiếng"]
            .map(|label| tempest_dap::protocol::CompletionItem {
                label: label.into(),
                text: None,
                sort_text: None,
                kind: Some("property".into()),
                start: None,
                length: None,
            })
            .into()),
    }
}

fn show_completion(view: &Entity<Foundation>, visual: &mut VisualTestContext, key: &str) {
    visual.simulate_keystrokes(key);
    let request = completion_request(view, visual);
    reply(view, visual, completion_reply(request));
    assert!(
        visual
            .debug_bounds("debug-console-completion-row-0")
            .is_some()
    );
}

#[gpui::test]
fn tab_opens_the_completion_list_above_the_input(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.a");
    show_completion(&view, &mut visual, "tab");
    let panel = visual.debug_bounds("debug-console-completion").unwrap();
    let input = visual.debug_bounds("debug-console-input").unwrap();
    assert!(panel.bottom() <= input.top());
    assert!(view.read_with(&visual, |view, _| view.debug_console_focused()));
}

#[gpui::test]
fn ctrl_space_opens_it_too(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "ctrl-space");
    assert_console_text(&view, &visual, "o.");
}

#[gpui::test]
fn only_the_latest_completion_request_can_open_the_list(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "tab");
    let old_request = completion_request(&view, &visual);
    visual.simulate_keystrokes("ctrl-space");
    let current = completion_request(&view, &visual);
    assert_ne!(old_request, current);
    reply(&view, &mut visual, completion_reply(old_request));
    assert!(visual.debug_bounds("debug-console-completion").is_none());
    reply(&view, &mut visual, completion_reply(current));
    assert!(visual.debug_bounds("debug-console-completion").is_some());
}

#[gpui::test]
fn tab_is_consumed_and_sends_nothing_without_the_capability(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_keystrokes("tab ctrl-space");
    paint(&mut visual);
    assert!(visual.debug_bounds("debug-console-completion").is_none());
    view.read_with(&visual, |view, _| {
        assert!(view.debug_console_focused());
        assert_eq!(view.debug_commands().len(), sent);
        assert!(view.debug.console_input.input.buffer.is_empty());
    });
}

#[gpui::test]
fn arrows_move_the_completion_selection_not_the_history(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    submit_expression(&mut visual, "17");
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "tab");
    visual.simulate_keystrokes("down down up");
    assert_console_text(&view, &visual, "o.");
    visual.simulate_keystrokes("enter");
    assert_console_text(&view, &visual, "o.atom");
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "17");
}

#[gpui::test]
fn enter_accepts_the_selected_completion_and_does_not_submit(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.a");
    show_completion(&view, &mut visual, "tab");
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_keystrokes("enter");
    paint(&mut visual);
    assert_console_text(&view, &visual, "o.alpha");
    assert!(visual.debug_bounds("debug-console-completion").is_none());
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        sent
    );
}

#[gpui::test]
fn tab_accepts_while_the_list_is_open(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.a");
    show_completion(&view, &mut visual, "tab");
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_keystrokes("tab");
    assert_console_text(&view, &visual, "o.alpha");
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        sent
    );
}

#[gpui::test]
fn escape_closes_the_list_and_keeps_the_input_focused(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "tab");
    visual.simulate_keystrokes("escape");
    paint(&mut visual);
    assert!(visual.debug_bounds("debug-console-completion").is_none());
    assert!(view.read_with(&visual, |view, _| view.debug_console_focused()));
}

#[gpui::test]
fn the_list_closes_when_the_session_resumes_or_ends(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "tab");
    emit(
        &view,
        &mut visual,
        SessionEvent::Continued {
            session: SessionId::ROOT,
            thread_id: 7,
            all_threads_continued: true,
        },
    );
    assert!(visual.debug_bounds("debug-console-completion").is_none());
    show_completion(&view, &mut visual, "tab");
    emit(
        &view,
        &mut visual,
        SessionEvent::Ended {
            reason: EndReason::Disconnected,
        },
    );
    assert!(visual.debug_bounds("debug-console-completion").is_none());
}

#[gpui::test]
fn tab_while_composing_commits_the_mark_and_opens_no_list(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    mark_console(&view, &mut visual);
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_keystrokes("tab");
    paint(&mut visual);
    view.read_with(&visual, |view, _| {
        assert!(view.debug.console_input.input.composition().is_none());
        assert_eq!(view.debug.console_input.input.buffer.serialize(), "tiếng");
        assert_eq!(view.debug_commands().len(), sent);
    });
    assert!(visual.debug_bounds("debug-console-completion").is_none());
}

#[gpui::test]
fn ctrl_space_while_composing_does_nothing(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    mark_console(&view, &mut visual);
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_keystrokes("ctrl-space");
    paint(&mut visual);
    view.read_with(&visual, |view, _| {
        let input = &view.debug.console_input.input;
        assert_eq!(input.composition().unwrap().text, "tiếng");
        assert!(input.buffer.is_empty());
        assert_eq!(view.debug_commands().len(), sent);
    });
    assert!(visual.debug_bounds("debug-console-completion").is_none());
}

#[gpui::test]
fn marked_text_filters_only_after_it_is_committed_even_with_the_list_open(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.");
    show_completion(&view, &mut visual, "tab");
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    mark_console(&view, &mut visual);
    visual.simulate_keystrokes("down up ctrl-space");
    paint(&mut visual);
    assert!(
        visual
            .debug_bounds("debug-console-completion-row-2")
            .is_some()
    );
    view.read_with(&visual, |view, _| {
        let list = view
            .debug
            .console_completion
            .as_ref()
            .unwrap()
            .list
            .as_ref()
            .unwrap();
        assert_eq!(list.selected, Some(0));
        assert_eq!(list.query(), "");
        assert!(view.debug.console_input.input.composition().is_some());
    });
    visual.simulate_keystrokes("enter");
    paint(&mut visual);
    assert_console_text(&view, &visual, "o.tiếng");
    assert!(
        visual
            .debug_bounds("debug-console-completion-row-1")
            .is_none()
    );
    view.read_with(&visual, |view, _| {
        let list = view
            .debug
            .console_completion
            .as_ref()
            .unwrap()
            .list
            .as_ref()
            .unwrap();
        assert_eq!(list.query(), "tiếng");
        assert!(view.debug.console_input.input.composition().is_none());
        assert_eq!(view.debug_commands().len(), sent);
    });
}

#[gpui::test]
fn client_filtering_tracks_committed_edits_and_caret_movement(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input("o.a");
    show_completion(&view, &mut visual, "tab");
    let sent = view.read_with(&visual, |view, _| view.debug_commands().len());
    visual.simulate_input("l");
    paint(&mut visual);
    assert!(
        visual
            .debug_bounds("debug-console-completion-row-0")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("debug-console-completion-row-1")
            .is_none()
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        sent
    );
    visual.simulate_keystrokes("home");
    paint(&mut visual);
    assert!(visual.debug_bounds("debug-console-completion").is_none());
}

#[gpui::test]
fn the_completion_list_stays_inside_the_window_in_both_themes(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = completion_input(cx);
    visual.simulate_input(&format!("/*{}*/ o.a", "long".repeat(100)));
    show_completion(&view, &mut visual, "tab");
    visual.simulate_resize(gpui::size(length(520.), length(540.)));
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        paint(&mut visual);
        let bounds = visual.debug_bounds("debug-console-completion").unwrap();
        let viewport = visual.update(|window, _| window.viewport_size());
        assert!(bounds.left() >= gpui::Pixels::ZERO && bounds.right() <= viewport.width);
        assert!(bounds.top() >= gpui::Pixels::ZERO && bounds.bottom() <= viewport.height);
    }
}

fn evaluation_reply(
    view: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    expected: &str,
    result: Result<&str, &str>,
) -> DebugReply {
    view.read_with(visual, |view, _| {
        let Some(DebugCommand::ConsoleEvaluate {
            ticket,
            entry,
            frame,
            expression,
        }) = view.debug_commands().last()
        else {
            panic!("expected console evaluation of {expected:?}");
        };
        assert_eq!(expression, expected);
        DebugReply::ConsoleEvaluate {
            ticket: *ticket,
            entry: *entry,
            frame: *frame,
            result: result
                .map(|value| tempest_dap::protocol::EvaluateResult {
                    result: value.into(),
                    type_name: None,
                    variables_reference: 0,
                })
                .map_err(str::to_owned),
        }
    })
}

#[gpui::test]
fn enter_evaluates_the_console_input_and_echoes_it_before_the_result(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input(" 1 + 2 ");
    visual.simulate_keystrokes("enter");
    let result = evaluation_reply(&view, &mut visual, "1 + 2", Ok("3"));
    view.read_with(&visual, |view, _| {
        assert!(view.text_target().unwrap().text().is_empty());
        assert!(matches!(view.debug.controller.console_row(0),
            Some(RowView::Input { text, pending: true, .. }) if text == "1 + 2"));
    });
    reply(&view, &mut visual, result);
    view.read_with(&visual, |view, _| {
        assert!(matches!(view.debug.controller.console_row(0),
            Some(RowView::Input { text, pending: false, .. }) if text == "1 + 2"));
        assert!(matches!(
            view.debug.controller.console_row(1),
            Some(RowView::Value { value: "3", .. })
        ));
    });
}

#[gpui::test]
fn shift_enter_inserts_a_newline_and_the_expression_is_sent_whole(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("1 +");
    visual.simulate_keystrokes("shift-enter");
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        1
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.text_target().unwrap().text()),
        "1 +\n"
    );
    visual.simulate_input("2");
    visual.simulate_keystrokes("enter");
    evaluation_reply(&view, &mut visual, "1 +\n2", Ok("3"));
    assert_eq!(
        view.read_with(&visual, |view, _| view.debug_commands().len()),
        2
    );
}

#[gpui::test]
fn an_empty_or_blank_input_submits_nothing(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_keystrokes("enter");
    visual.simulate_input("  ");
    visual.simulate_keystrokes("shift-enter enter");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.debug_commands().len(), 1);
        assert!(view.debug.controller.console().is_empty());
    });
}

#[gpui::test]
fn the_input_grows_to_the_line_limit_then_scrolls(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    let field_height = |visual: &mut VisualTestContext| {
        visual
            .debug_bounds("debug-console-input")
            .unwrap()
            .size
            .height
    };
    let single = field_height(&mut visual);
    visual.simulate_input("one");
    for line in ["two", "three", "four", "five", "six", "seven"] {
        visual.simulate_keystrokes("shift-enter");
        visual.simulate_input(line);
        paint(&mut visual);
        let (line_height, y_scroll) = view.read_with(&visual, |view, cx| {
            (
                length(cx.global::<ThemeAdapter>().scales.typography.ui_md.line),
                view.debug.console_input.scroll.y,
            )
        });
        if line == "two" {
            assert_eq!(field_height(&mut visual), single + line_height);
        }
        if line == "six" {
            assert_eq!(field_height(&mut visual), single + line_height * 5.);
            assert_eq!(y_scroll, gpui::Pixels::ZERO);
        }
        if line == "seven" {
            assert_eq!(field_height(&mut visual), single + line_height * 5.);
            assert_eq!(y_scroll, line_height);
        }
    }
}

#[gpui::test]
fn the_input_is_disabled_when_idle_and_while_starting(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = setup(cx, false);
    for (start, expected) in [(false, "No debug session"), (true, "Starting…")] {
        if start {
            launch(&fixture, cx);
            paint(&mut visual);
            click(&mut visual, "debug-tab-console");
        }
        click(&mut visual, "debug-console-input");
        assert!(!view.read_with(&visual, |view, _| view.debug_console_focused()));
        assert_eq!(
            view.read_with(&visual, |view, _| view.console_input_placeholder()),
            expected
        );
        visual.simulate_keystrokes("x enter shift-enter");
        view.read_with(&visual, |view, _| {
            assert_eq!(view.debug_commands().len(), usize::from(start));
            assert!(view.debug.console_input.input.text().is_empty());
            assert!(view.debug.controller.console().is_empty());
        });
    }
}

#[gpui::test]
fn the_running_placeholder_names_the_global_scope(cx: &mut TestAppContext) {
    let (_fixture, view, visual) = running_input(cx);
    assert_eq!(
        view.read_with(&visual, |view, _| view.console_input_placeholder()),
        "Running — expressions evaluate in the global scope"
    );
}

#[gpui::test]
fn the_draft_stays_visible_and_editable_while_the_stack_loads(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("foo");
    visual.simulate_keystrokes("shift-left shift-left shift-left");
    paint(&mut visual);
    let before = visual.debug_bounds("debug-console-input").unwrap();
    let has_painted_selection =
        |visual: &mut VisualTestContext, field: gpui::Bounds<gpui::Pixels>| {
            visual.update(|window, app| {
                let a = app.global::<ThemeAdapter>();
                let ink = crate::theme_adapter::color(a.theme.color.editor_selection);
                let field = field.scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background == ink.into() && field.contains(&quad.bounds.center())
                })
            })
        };
    assert!(has_painted_selection(&mut visual, before));

    view.update(&mut visual, |view, cx| stopped(view, cx));
    paint(&mut visual);
    let loading = visual.debug_bounds("debug-console-input").unwrap();
    assert!(
        has_painted_selection(&mut visual, loading),
        "the selection over foo disappeared while the stack loaded"
    );
    assert_eq!(loading.size.height, before.size.height);
    assert_console_text(&view, &visual, "\nfoo");
    visual.simulate_keystrokes("right");
    visual.simulate_input("x");
    visual.simulate_keystrokes("enter");
    assert_console_text(&view, &visual, "\nfoox");
    view.read_with(&visual, |view, _| {
        assert!(view.debug.controller.console().is_empty());
        assert!(
            !view
                .debug_commands()
                .iter()
                .any(|command| { matches!(command, DebugCommand::ConsoleEvaluate { .. }) })
        );
    });

    let ticket = view.read_with(&visual, |view, _| {
        let controller = &view.debug.controller;
        controller.ticket(controller.selected_session().unwrap())
    });
    reply(
        &view,
        &mut visual,
        DebugReply::Frames {
            ticket,
            thread: 7,
            result: Ok(vec![StackFrame {
                id: 41,
                name: "paused".into(),
                line: 1,
                column: 1,
                source: None,
            }]),
        },
    );
    visual.simulate_keystrokes("enter");
    view.read_with(&visual, |view, _| {
        assert!(matches!(
            view.debug_commands().last(),
            Some(DebugCommand::ConsoleEvaluate { ticket: target, frame: Some(frame), expression, .. })
                if *target == ticket && frame.id == 41 && expression == "foox"
        ));
    });
}

#[gpui::test]
fn result_error_and_pending_rows_paint_in_both_themes(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    for (expression, outcome) in [("one", Ok("42")), ("two", Err("ReferenceError"))] {
        visual.simulate_input(expression);
        visual.simulate_keystrokes("enter");
        let result = evaluation_reply(&view, &mut visual, expression, outcome);
        reply(&view, &mut visual, result);
    }
    visual.simulate_input("three");
    visual.simulate_keystrokes("enter");
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        paint(&mut visual);
        for row in [
            "debug-console-row-1",
            "debug-console-row-3",
            "debug-console-row-4",
        ] {
            assert!(visual.debug_bounds(row).is_some());
        }
        view.read_with(&visual, |view, _| {
            assert!(matches!(
                view.debug.controller.console_row(1),
                Some(RowView::Value { value: "42", .. })
            ));
            assert!(matches!(
                view.debug.controller.console_row(3),
                Some(RowView::Error("ReferenceError"))
            ));
            assert!(matches!(
                view.debug.controller.console_row(4),
                Some(RowView::Input { pending: true, .. })
            ));
        });
    }
}

#[gpui::test]
fn escape_without_a_mark_returns_focus_to_the_editor(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("draft");
    visual.simulate_keystrokes("escape");
    view.read_with(&visual, |view, _| {
        assert!(view.editor_focused());
        assert!(!view.debug_console_focused());
        assert_eq!(view.debug.console_input.input.text(), "draft");
    });
}

fn mark_console(view: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            gpui::EntityInputHandler::replace_and_mark_text_in_range(
                view, None, "tiếng", None, window, cx,
            );
        });
    });
    paint(visual);
}

#[gpui::test]
fn the_console_input_shows_telex_marked_text(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    mark_console(&view, &mut visual);
    assert!(visual.debug_bounds("debug-console-input").is_some());
    view.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert_eq!(input.composition().unwrap().text, "tiếng");
        assert_eq!(input.text(), "tiếng");
        assert!(input.buffer.is_empty());
    });
}

#[gpui::test]
fn blurring_the_console_while_the_stack_loads_commits_the_telex_mark(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    mark_console(&view, &mut visual);
    view.update(&mut visual, |view, cx| stopped(view, cx));
    paint(&mut visual);
    blur_console_and_assert_committed(&view, &mut visual);
}

#[gpui::test]
fn blurring_the_console_after_the_session_ends_commits_the_telex_mark(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    mark_console(&view, &mut visual);
    emit(
        &view,
        &mut visual,
        SessionEvent::Ended {
            reason: EndReason::Disconnected,
        },
    );
    assert!(!view.read_with(&visual, |view, _| view.debug_console_focused()));
    blur_console_and_assert_committed(&view, &mut visual);
}

fn blur_console_and_assert_committed(view: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.focus_region(crate::state::focus::FocusRegion::Editor, window, cx);
        });
    });
    view.read_with(visual, |view, _| {
        let input = &view.debug.console_input.input;
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert!(input.composition().is_none());
        assert!(!view.debug_console_focused());
    });
}

fn assert_commits_mark_only(cx: &mut TestAppContext, key: &str) {
    let (_fixture, view, mut visual) = running_input(cx);
    mark_console(&view, &mut visual);
    visual.simulate_keystrokes(key);
    view.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert_eq!(view.debug_commands().len(), 1);
        assert!(view.debug.controller.console().is_empty());
    });
}

#[gpui::test]
fn enter_while_composing_in_the_console_input_commits_the_mark_and_does_not_submit(
    cx: &mut TestAppContext,
) {
    assert_commits_mark_only(cx, "enter");
}

#[gpui::test]
fn shift_enter_while_composing_commits_the_mark_and_inserts_no_newline(cx: &mut TestAppContext) {
    assert_commits_mark_only(cx, "shift-enter");
}

#[gpui::test]
fn tab_while_composing_in_the_console_input_commits_the_mark_only(cx: &mut TestAppContext) {
    assert_commits_mark_only(cx, "tab");
}

#[gpui::test]
fn escape_while_composing_in_the_console_input_clears_the_mark_and_keeps_focus(
    cx: &mut TestAppContext,
) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("draft ");
    mark_console(&view, &mut visual);
    visual.simulate_keystrokes("escape");
    view.read_with(&visual, |view, _| {
        assert!(view.debug_console_focused());
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.text(), "draft ");
        assert!(view.debug.controller.console().is_empty());
    });
}

#[gpui::test]
fn arrows_while_composing_leave_the_console_mark_and_caret_in_place(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("draft");
    visual.simulate_keystrokes("shift-enter");
    mark_console(&view, &mut visual);
    let selection = view.read_with(&visual, |view, _| {
        view.text_target().unwrap().visible_snapshot().1
    });
    for key in ["up", "down"] {
        visual.simulate_keystrokes(key);
        view.read_with(&visual, |view, _| {
            let input = view.text_target().unwrap();
            assert_eq!(input.composition().unwrap().text, "tiếng");
            assert_eq!(input.visible_snapshot().1, selection);
        });
    }
}

#[gpui::test]
fn console_input_ime_bounds_follow_the_painted_field(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;

    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("x");
    visual.simulate_keystrokes("shift-enter");
    mark_console(&view, &mut visual);
    let field = visual.debug_bounds("debug-console-input").unwrap();
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            let bounds = view.input.line_bounds.unwrap();
            let first = view.bounds_for_range(0..1, bounds, window, cx).unwrap();
            let mark = view.bounds_for_range(2..7, bounds, window, cx).unwrap();
            assert!(mark.top() > first.top());
            assert!(field.contains(&mark.origin) && field.contains(&mark.bottom_right()));
            assert_eq!(
                view.character_index_for_point(point(mark.right(), mark.center().y), window, cx),
                Some(7)
            );
        });
    });
}

fn submit_expression(visual: &mut VisualTestContext, expression: &str) {
    visual.simulate_input(expression);
    visual.simulate_keystrokes("enter");
}

fn assert_console_text(view: &Entity<Foundation>, visual: &VisualTestContext, expected: &str) {
    view.read_with(visual, |view, _| {
        assert!(view.debug_console_focused());
        assert_eq!(view.debug.console_input.input.text(), expected);
    });
}

#[gpui::test]
fn up_and_down_walk_the_history_and_restore_the_draft(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    submit_expression(&mut visual, "2");
    visual.simulate_input("  draft  ");
    for (key, expected) in [
        ("down", "  draft  "),
        ("up", "2"),
        ("up", "1"),
        ("up", "1"),
        ("down", "2"),
        ("down", "  draft  "),
        ("down", "  draft  "),
    ] {
        visual.simulate_keystrokes(key);
        assert_console_text(&view, &visual, expected);
    }
}

#[gpui::test]
fn up_inside_a_multiline_input_moves_the_caret_before_reaching_history(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    visual.simulate_input("first");
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("second");
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "first\nsecond");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.console_input.input.selections,
            SelectionSet::caret("first".len())
        );
    });
    visual.simulate_keystrokes("down");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.console_input.input.selections,
            SelectionSet::caret("first\nsecond".len())
        );
    });
    visual.simulate_keystrokes("up up");
    assert_console_text(&view, &visual, "1");
    visual.simulate_keystrokes("down");
    assert_console_text(&view, &visual, "first\nsecond");
}

#[gpui::test]
fn a_recalled_entry_puts_the_caret_at_its_end(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    visual.simulate_input("1 +");
    visual.simulate_keystrokes("shift-enter");
    submit_expression(&mut visual, "2");
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "1 +\n2");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug.console_input.input.selections,
            SelectionSet::caret("1 +\n2".len())
        );
    });
    visual.simulate_keystrokes("up down");
    assert_console_text(&view, &visual, "1 +\n2");
    visual.simulate_keystrokes("down");
    assert_console_text(&view, &visual, "");
}

#[gpui::test]
fn a_resubmitted_expression_moves_to_the_front_once(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    submit_expression(&mut visual, "2");
    visual.simulate_keystrokes("up up enter");
    evaluation_reply(&view, &mut visual, "1", Ok("1"));
    for expected in ["1", "2", "2"] {
        visual.simulate_keystrokes("up");
        assert_console_text(&view, &visual, expected);
    }
}

#[gpui::test]
fn console_history_keeps_only_the_latest_fifty_submissions(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    for n in 0..=50 {
        submit_expression(&mut visual, &n.to_string());
    }
    for n in (1..=50).rev() {
        visual.simulate_keystrokes("up");
        assert_console_text(&view, &visual, &n.to_string());
    }
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "1");
}

#[gpui::test]
fn console_history_is_separate_from_the_evaluate_dialog(cx: &mut TestAppContext) {
    let (_fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    view.update(&mut visual, |view, cx| {
        stopped(view, cx);
        let controller = &view.debug.controller;
        let ticket = controller.ticket(controller.selected_session().unwrap());
        view.debug_reply(
            DebugReply::Frames {
                ticket,
                thread: 7,
                result: Ok(vec![StackFrame {
                    id: 1,
                    name: "add".into(),
                    line: 1,
                    column: 1,
                    source: None,
                }]),
            },
            cx,
        );
    });
    visual.simulate_keystrokes("escape alt-f8 up");
    view.read_with(&visual, |view, _| {
        assert!(view.evaluate_focused());
        assert!(view.text_target().unwrap().text().is_empty());
    });
    submit_expression(&mut visual, "2");
    visual.simulate_keystrokes("up");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.text_target().unwrap().text(), "2");
    });
    visual.simulate_keystrokes("escape");
    paint(&mut visual);
    click(&mut visual, "debug-console-input");
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "1");
}

#[gpui::test]
fn console_history_survives_a_session_end_and_a_new_launch(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    emit(
        &view,
        &mut visual,
        SessionEvent::Ended {
            reason: EndReason::Disconnected,
        },
    );
    let mut visual = relaunch_console(&fixture, &view, cx);
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "1");
}

fn relaunch_console(
    fixture: &Fixture,
    view: &Entity<Foundation>,
    cx: &mut TestAppContext,
) -> VisualTestContext {
    launch(fixture, cx);
    view.update(cx, |view, cx| view.debug_reply(DebugReply::Started, cx));
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    emit(
        view,
        &mut visual,
        SessionEvent::Thread {
            session: SessionId::ROOT,
            thread_id: 7,
            started: true,
        },
    );
    paint(&mut visual);
    click(&mut visual, "debug-tab-console");
    click(&mut visual, "debug-console-input");
    visual
}

#[gpui::test]
fn switching_projects_discards_console_history(cx: &mut TestAppContext) {
    let (fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    let run_configs = view.read_with(&visual, |view, _| view.run_configs.saved.clone());
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "1");
    drop(view);

    // Reopening the original project also proves the history was never persisted.
    for path in [&fixture.next, &fixture.project] {
        cx.update(|app| {
            app.dispatch_action(&crate::project_switch::OpenRecentProject { path: path.clone() });
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        paint(&mut visual);
        cx.run_until_parked();
        fixture.view(cx).update(cx, |view, cx| {
            assert_eq!(view.project_root.as_ref(), Some(path));
            if path == &fixture.next {
                assert!(view.trust_dialog_visible());
                view.answer_folder_trust(false, cx);
            }
        });
        paint(&mut visual);
    }
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.run_configs.saved = run_configs;
        view.run_configs.selected = Some(Selection::Saved(0));
        view.recheck_run_selection();
        cx.notify();
    });
    let mut visual = relaunch_console(&fixture, &view, cx);
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "");
}

#[gpui::test]
fn up_and_down_while_composing_keep_the_mark_the_caret_and_the_history_position(
    cx: &mut TestAppContext,
) {
    let (_fixture, view, mut visual) = running_input(cx);
    submit_expression(&mut visual, "1");
    submit_expression(&mut visual, "2");
    visual.simulate_input("draft");
    visual.simulate_keystrokes("up");
    assert_console_text(&view, &visual, "2");
    mark_console(&view, &mut visual);
    let selection = view.read_with(&visual, |view, _| {
        view.text_target().unwrap().visible_snapshot().1
    });
    for key in ["up", "down"] {
        visual.simulate_keystrokes(key);
        view.read_with(&visual, |view, _| {
            let input = view.text_target().unwrap();
            assert_eq!(input.composition().unwrap().text, "tiếng");
            assert_eq!(input.visible_snapshot().1, selection);
            assert_eq!(input.buffer.serialize(), "2");
        });
    }
    visual.simulate_keystrokes("escape down");
    assert_console_text(&view, &visual, "draft");
}

const CONSOLE_SCENES: [(&str, &str); 6] = [
    ("debug-console", "debug-console-input"),
    ("debug-console-repl", "debug-console-toggle-5"),
    ("debug-console-multiline", "debug-console-input"),
    ("debug-console-telex", "debug-console-input"),
    ("debug-console-completion", "debug-console-completion-row-1"),
    ("debug-console-running", "debug-console-row-3"),
];

fn with_console_scene(
    cx: &mut TestAppContext,
    name: &str,
    check: impl FnOnce(DebugScene, &Entity<Foundation>, &mut VisualTestContext),
) {
    let scene = find(name).expect(name);
    let [Step::ShowShell, Step::Debug(kind)] = scene.steps else {
        panic!("{name} should drive the Debug scene directly");
    };
    let fixture = Fixture::new(cx, true);
    std::fs::write(
        fixture.project.join("server.js"),
        "function start() {\n  const port = 3000;\n  const config = { host: 'localhost', retries: 3 };\n  console.log(`Listening on ${config.host}:${port}`);\n  return port;\n}\n\nstart();\n",
    )
    .unwrap();
    let view = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for _ in 0..3 {
        visual.update(|window, app| {
            view.update(app, |view, cx| {
                if !view.debug_scene_ready(*kind) {
                    view.arrange_debug_scene(*kind, &fixture.project, window, cx);
                }
            });
        });
        visual.run_until_parked();
    }
    assert!(
        view.read_with(&visual, |view, _| view.debug_scene_ready(*kind)),
        "{name}"
    );
    check(*kind, &view, &mut visual);
}

#[gpui::test]
fn console_scenes_arrange_and_paint_in_both_themes(cx: &mut TestAppContext) {
    for (name, selector) in CONSOLE_SCENES {
        with_console_scene(cx, name, |_, view, visual| {
            for appearance in [Appearance::Dark, Appearance::Light] {
                visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
                paint(visual);
                let input = visual.debug_bounds("debug-console-input").unwrap();
                let bounds = visual.debug_bounds(selector).expect(selector);
                if name == "debug-console-repl" {
                    assert!(visual.debug_bounds("debug-console-toggle-9").is_some());
                }
                view.read_with(visual, |view, app| {
                    let state = &view.debug.console_input.input;
                    let controller = &view.debug.controller;
                    match name {
                        "debug-console" => assert!(matches!(
                            controller.console_input_state(),
                            crate::state::debug::ConsoleInputState::Paused
                        )),
                        "debug-console-repl" => {
                            assert!(matches!(
                                controller.console_row(3),
                                Some(RowView::Value { value: "4", .. })
                            ));
                            assert!(matches!(
                                controller.console_row(6),
                                Some(RowView::Value {
                                    name: Some("host"),
                                    ..
                                })
                            ));
                            assert!(matches!(controller.console_row(8), Some(RowView::Error(_))));
                            assert!(matches!(
                                controller.console_row(10),
                                Some(RowView::Value {
                                    name: Some("status"),
                                    ..
                                })
                            ));
                        }
                        "debug-console-multiline" => {
                            let head = state.selections.selections[0].head;
                            assert_eq!(state.buffer.line_count(), 3);
                            assert_eq!(state.buffer.byte_to_line(head), 1);
                            assert!(view.debug_console_focused() && view.caret_visible(app));
                        }
                        "debug-console-telex" => {
                            assert_eq!(state.composition().unwrap().text, "tiếng");
                            assert!(state.buffer.is_empty() && view.debug_console_focused());
                        }
                        "debug-console-completion" => {
                            let completion = view.debug.console_completion.as_ref().unwrap();
                            let list = completion.list.as_ref().unwrap();
                            assert!(list.items.len() >= 2);
                            assert_eq!(list.selected, Some(1));
                            assert!(bounds.bottom() <= input.top());
                        }
                        "debug-console-running" => {
                            assert_eq!(controller.phase, crate::state::debug::Phase::Running);
                            assert_eq!(
                                view.console_input_placeholder(),
                                "Running — expressions evaluate in the global scope"
                            );
                            assert!(matches!(
                                controller.console_row(3),
                                Some(RowView::Value {
                                    value: "'node'",
                                    ..
                                })
                            ));
                        }
                        _ => unreachable!(),
                    }
                });
            }
        });
    }
}

#[gpui::test]
fn console_scenes_leave_no_pending_row(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc, time::Duration};

    for (name, _) in CONSOLE_SCENES {
        with_console_scene(cx, name, |kind, view, visual| {
            let (row_count, command_count) = view.read_with(visual, |view, _| {
                (
                    view.debug.controller.console().len(),
                    view.debug_commands().len(),
                )
            });
            visual.update(|window, app| {
                view.update(app, |view, cx| {
                    let root = view.project_root.clone().unwrap();
                    view.arrange_debug_scene(kind, &root, window, cx);
                });
            });
            visual.run_until_parked();
            view.read_with(visual, |view, _| {
                let controller = &view.debug.controller;
                assert!(view.debug_scene_ready(kind), "{name}");
                assert_eq!(controller.console().len(), row_count, "{name}");
                assert_eq!(view.debug_commands().len(), command_count, "{name}");
                assert!(!controller.scopes_pending, "{name}");
                assert!(
                    view.debug
                        .console_completion
                        .as_ref()
                        .is_none_or(|completion| completion.list.is_some()),
                    "{name}"
                );
                for index in 0..row_count {
                    let row = controller.console_row(index).unwrap();
                    assert!(
                        !matches!(
                            row,
                            RowView::Pending
                                | RowView::Input { pending: true, .. }
                                | RowView::Value { loading: true, .. }
                        ),
                        "{name} row {index}: {row:?}"
                    );
                }
            });
            // Like the scene driver, deliver the ready paint and its queued frame work
            // before measuring whether the scene keeps scheduling redraws.
            paint(visual);
            visual.update(|window, app| window.simulate_next_frame(app));
            visual.run_until_parked();

            let notifications = Rc::new(Cell::new(0));
            let count = notifications.clone();
            visual.update(|_, app| {
                app.observe(view, move |_, _| count.set(count.get() + 1))
                    .detach();
            });
            let mut frames = 0;
            for _ in 0..20 {
                visual.executor().advance_clock(Duration::from_millis(100));
                visual.run_until_parked();
                frames += visual.update(|window, app| window.simulate_next_frame(app));
                visual.run_until_parked();
            }
            assert_eq!(
                (notifications.get(), frames),
                (0, 0),
                "{name} redraws after ready"
            );
        });
    }
}
