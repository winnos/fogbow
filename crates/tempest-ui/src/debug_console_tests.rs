use gpui::{Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};
use tempest_dap::{
    MAX_OUTPUT_ENTRIES, OutputCategory, SessionEvent, SessionId, protocol::Variable,
};

use crate::{
    debug_tests::{launch, node_fixture},
    foundation::Foundation,
    run_tests::Fixture,
    state::{
        debug::{DebugCommand, DebugReply, EvaluatePurpose},
        debug_console::RowView,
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
    assert!(visual.debug_bounds("debug-console").is_none());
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
