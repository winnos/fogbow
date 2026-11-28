use gpui::{
    Bounds, Entity, EntityInputHandler, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, size,
};
use tempest_text::{Change, EditKind, Transaction};

use crate::{
    actions,
    debug_tests::{launch, node_fixture},
    foundation::Foundation,
    input::tests::{setup, state},
    state::{
        actions::ActionId,
        breakpoints::{LineBreakpoint, Options},
        debug::{DebugCommand, DebugReply},
        focus::FocusRegion,
        scenes::{BreakpointScene, Step},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const SOURCE: &[u8] = b"const one = 1;\nconst two = 2;\nconst three = 3;\n";
const PANEL: &str = "breakpoint-popover";
const ENABLED: &str = "breakpoint-popover-enabled";
const SUSPEND: &str = "breakpoint-popover-suspend";
const CONDITION: &str = "breakpoint-popover-condition";
const HIT: &str = "breakpoint-popover-hit-count";
const LOG: &str = "breakpoint-popover-log-message";
const DISABLED_LOG: &str = "breakpoint-popover-log-message-disabled";
const REMOVE: &str = "breakpoint-popover-remove";
const WARNING: &str = "breakpoint-popover-warning";

fn draw(v: &mut VisualTestContext) {
    v.run_until_parked();
    v.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn geometry(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    row: usize,
) -> (Bounds<Pixels>, f32) {
    draw(v);
    v.update(|window, cx| owner.read(cx).breakpoint_geometry(row, window, cx).unwrap())
}

fn press(v: &mut VisualTestContext, p: Point<Pixels>, button: MouseButton, mods: Modifiers) {
    v.simulate_mouse_down(p, button, mods);
    v.simulate_mouse_up(p, button, mods);
    draw(v);
}

fn gutter_press(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    row: usize,
    button: MouseButton,
    mods: Modifiers,
) {
    let p = geometry(owner, v, row).0.center();
    press(v, p, button, mods);
}

fn toggle(owner: &Entity<Foundation>, v: &mut VisualTestContext, row: usize) {
    owner.update(v, |view, cx| view.toggle_breakpoint_at(row, cx));
}

fn open(owner: &Entity<Foundation>, v: &mut VisualTestContext, row: usize) {
    gutter_press(owner, v, row, MouseButton::Right, Modifiers::default());
    assert!(v.debug_bounds(PANEL).is_some());
}

fn edit(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 0);
    open(&owner, &mut v, 0);
    (tmp, owner, v)
}

fn lines(owner: &Entity<Foundation>, v: &VisualTestContext) -> Vec<LineBreakpoint> {
    owner.read_with(v, |view, _| {
        view.documents.active().unwrap().breakpoints.rows().to_vec()
    })
}

fn field(owner: &Entity<Foundation>, v: &VisualTestContext) -> String {
    owner.read_with(v, |view, _| view.text_target().unwrap().text())
}

fn click(v: &mut VisualTestContext, selector: &'static str) {
    let p = v.debug_bounds(selector).expect(selector).center();
    v.simulate_click(p, Modifiers::default());
    draw(v);
}

fn assert_field(owner: &Entity<Foundation>, v: &mut VisualTestContext, selector: &'static str) {
    let bounds = v.debug_bounds(selector).expect(selector);
    owner.read_with(v, |view, _| {
        assert_eq!(view.focus.owner(), FocusRegion::Query);
        assert!(view.text_target().is_some());
        assert!(bounds.contains(&view.input.line_bounds.unwrap().center()));
    });
}

fn marks(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
    });
    draw(v);
}

fn telex(owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    for text in ["t", "ti", "tiê", "tiếng"] {
        marks(owner, v, text);
    }
}

fn text_point(owner: &Entity<Foundation>, v: &mut VisualTestContext, row: usize) -> Point<Pixels> {
    let (disc, gutter_right) = geometry(owner, v, row);
    let x = owner.read_with(v, |_, cx| cx.global::<ThemeAdapter>().scales.space.step_3);
    point(length(gutter_right + x), disc.center().y)
}

#[gpui::test]
fn right_click_on_a_disc_opens_the_popover_and_not_the_editor_menu(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 0);
    open(&owner, &mut v, 0);
    assert!(!owner.read_with(&v, |view, _| view.editor_menu_visible()));
    assert_field(&owner, &mut v, CONDITION);
}

#[gpui::test]
fn control_click_on_a_disc_opens_the_popover(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 0);
    gutter_press(&owner, &mut v, 0, MouseButton::Left, Modifiers::control());
    assert!(v.debug_bounds(PANEL).is_some());
    assert!(!owner.read_with(&v, |view, _| view.editor_menu_visible()));
}

#[gpui::test]
fn right_click_on_a_row_without_a_breakpoint_keeps_the_editor_menu(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 0);
    gutter_press(&owner, &mut v, 1, MouseButton::Right, Modifiers::default());
    assert!(owner.read_with(&v, |view, _| view.editor_menu_visible()));
    assert!(v.debug_bounds(PANEL).is_none());
    assert_eq!(lines(&owner, &v).len(), 1);
}

#[gpui::test]
fn shift_click_in_the_breakpoint_target_adds_a_logpoint_and_focuses_log_message(
    cx: &mut TestAppContext,
) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut v = VisualTestContext::from_window(fixture.window.into(), cx);
    launch(&fixture, cx);
    owner.update(&mut v, |view, cx| view.debug_reply(DebugReply::Started, cx));
    draw(&mut v);
    let before = owner.read_with(&v, |view, _| view.debug_commands().len());
    gutter_press(&owner, &mut v, 1, MouseButton::Left, Modifiers::shift());
    assert_eq!(lines(&owner, &v)[0].row, 1);
    assert_eq!(
        lines(&owner, &v)[0].options.log_message.as_deref(),
        Some("Breakpoint reached: app.js:2")
    );
    owner.read_with(&v, |view, _| {
        assert!(matches!(
            &view.debug_commands()[before..],
            [DebugCommand::SetBreakpoints { breakpoints, .. }]
                if breakpoints.len() == 1
                    && breakpoints[0].log_message.as_deref() == Some("Breakpoint reached: app.js:2")
        ));
    });
    assert_field(&owner, &mut v, LOG);
    v.simulate_input("Value: {two}");
    v.simulate_keystrokes("enter");
    assert_eq!(
        lines(&owner, &v)[0].options.log_message.as_deref(),
        Some("Value: {two}")
    );
    gutter_press(&owner, &mut v, 1, MouseButton::Left, Modifiers::shift());
    assert_eq!(lines(&owner, &v).len(), 1);
    assert!(v.debug_bounds(PANEL).is_some());
}

#[gpui::test]
fn shift_click_outside_the_breakpoint_target_still_extends_the_selection(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    let p = text_point(&owner, &mut v, 2);
    press(&mut v, p, MouseButton::Left, Modifiers::shift());
    let (_, selection) = state(&owner, &v);
    assert_eq!(selection.anchor, 0);
    assert!(selection.head > 28);
    assert!(lines(&owner, &v).is_empty());
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn shift_click_on_numbers_in_a_file_without_breakpoint_support_extends_the_selection(
    cx: &mut TestAppContext,
) {
    let (tmp, owner, mut v) = setup(cx, SOURCE);
    let path = tmp.path().join("config.json");
    std::fs::write(&path, "{\n  \"one\": 1\n}\n").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    gutter_press(&owner, &mut v, 1, MouseButton::Left, Modifiers::shift());
    let (_, selection) = state(&owner, &v);
    assert_eq!(selection.anchor, 0);
    assert_eq!(selection.head, 2);
    assert!(lines(&owner, &v).is_empty());
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn edit_breakpoint_opens_the_popover_for_the_caret_row(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 1);
    owner.update(&mut v, |view, cx| view.select_at(15, false, false, cx));
    draw(&mut v);
    let id = ActionId::from_identifier("EditBreakpoint").expect("edit breakpoint action");
    v.update(|window, cx| window.dispatch_action(actions::action(id), cx));
    draw(&mut v);
    v.simulate_input("two > 0");
    v.simulate_keystrokes("enter");
    assert_eq!(
        lines(&owner, &v)[0].options.condition.as_deref(),
        Some("two > 0")
    );
}

#[gpui::test]
fn enter_applies_every_field_and_sends_one_set_breakpoints(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut v = VisualTestContext::from_window(fixture.window.into(), cx);
    toggle(&owner, &mut v, 0);
    toggle(&owner, &mut v, 1);
    owner.update(&mut v, |view, cx| view.toggle_breakpoint_enabled_at(0, cx));
    launch(&fixture, cx);
    owner.update(&mut v, |view, cx| view.debug_reply(DebugReply::Started, cx));
    draw(&mut v);
    let before = owner.read_with(&v, |view, _| view.debug_commands().len());
    open(&owner, &mut v, 0);
    click(&mut v, ENABLED);
    click(&mut v, CONDITION);
    v.simulate_input("x > 0");
    click(&mut v, HIT);
    v.simulate_input(">= 2");
    click(&mut v, SUSPEND);
    click(&mut v, LOG);
    v.simulate_input("Reached {x}");
    assert_eq!(lines(&owner, &v)[0].options, Options::default());
    v.simulate_keystrokes("enter");
    draw(&mut v);
    let line = &lines(&owner, &v)[0];
    assert!(line.enabled);
    assert_eq!(
        line.options,
        Options {
            condition: Some("x > 0".into()),
            hit_condition: Some(">= 2".into()),
            log_message: Some("Reached {x}".into()),
        }
    );
    assert!(v.debug_bounds(PANEL).is_none());
    owner.read_with(&v, |view, _| {
        assert!(matches!(
            &view.debug_commands()[before..],
            [DebugCommand::SetBreakpoints { path, breakpoints, .. }]
                if *path == fixture.project.join("app.js")
                    && breakpoints.iter().map(|line| line.line).eq([1, 2])
                    && breakpoints[0].condition.as_deref() == Some("x > 0")
                    && breakpoints[0].hit_condition.as_deref() == Some(">= 2")
                    && breakpoints[0].log_message.as_deref() == Some("Reached {x}")
        ));
    });
}

#[gpui::test]
fn a_click_outside_applies_the_draft_and_closes(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_input("one > 0");
    let (disc, _) = geometry(&owner, &mut v, 0);
    let p = v.debug_bounds(PANEL).unwrap().top_right();
    press(
        &mut v,
        point(p.x, disc.center().y),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(
        lines(&owner, &v)[0].options.condition.as_deref(),
        Some("one > 0")
    );
    assert!(v.debug_bounds(PANEL).is_none());
    assert!(owner.read_with(&v, |view, _| view.editor_focused()));
    assert!(state(&owner, &v).1.head > 0);
}

#[gpui::test]
fn escape_closes_and_applies_the_draft(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_input("one > 0");
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(
        lines(&owner, &v)[0].options.condition.as_deref(),
        Some("one > 0")
    );
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn closing_an_unchanged_draft_sends_nothing(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut v = VisualTestContext::from_window(fixture.window.into(), cx);
    toggle(&owner, &mut v, 0);
    launch(&fixture, cx);
    owner.update(&mut v, |view, cx| view.debug_reply(DebugReply::Started, cx));
    draw(&mut v);
    let before = owner.read_with(&v, |view, _| view.debug_commands().len());
    open(&owner, &mut v, 0);
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert!(v.debug_bounds(PANEL).is_none());
    assert_eq!(
        owner.read_with(&v, |view, _| view.debug_commands().len()),
        before
    );
}

#[gpui::test]
fn suspend_off_with_an_empty_message_uses_the_default_log_message(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut v = VisualTestContext::from_window(fixture.window.into(), cx);
    let path = fixture.project.join("src/{one}.js");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, SOURCE).unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    draw(&mut v);
    toggle(&owner, &mut v, 0);
    open(&owner, &mut v, 0);
    click(&mut v, SUSPEND);
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert!(v.debug_bounds(PANEL).is_none());
    assert_eq!(
        lines(&owner, &v)[0].options.log_message.as_deref(),
        Some(r#"Breakpoint reached: src/{"\u007B"}one{"\u007D"}.js:1"#)
    );
}

#[gpui::test]
fn tab_moves_between_the_fields_in_order(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    assert_field(&owner, &mut v, CONDITION);
    v.simulate_keystrokes("tab");
    draw(&mut v);
    assert_field(&owner, &mut v, HIT);
    v.simulate_keystrokes("tab");
    assert!(owner.read_with(&v, |view, _| view.text_target().is_none()));
    v.simulate_keystrokes("shift-tab");
    draw(&mut v);
    assert_field(&owner, &mut v, HIT);
    v.simulate_keystrokes("shift-tab shift-tab space tab tab tab");
    draw(&mut v);
    assert_field(&owner, &mut v, LOG);
}

#[gpui::test]
fn suspended_log_message_stays_visible_and_keeps_its_draft(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    let panel = v.debug_bounds(PANEL).unwrap();
    let log = v.debug_bounds(LOG).unwrap();
    assert!(
        v.debug_bounds(DISABLED_LOG).is_some(),
        "disabled log message is missing"
    );

    v.simulate_keystrokes("tab tab");
    assert!(owner.read_with(&v, |view, _| view.text_target().is_none()));
    click(&mut v, LOG);
    assert!(owner.read_with(&v, |view, _| view.text_target().is_none()));

    click(&mut v, SUSPEND);
    assert_eq!(v.debug_bounds(PANEL), Some(panel));
    assert_eq!(v.debug_bounds(LOG), Some(log));
    assert!(v.debug_bounds(DISABLED_LOG).is_none());
    click(&mut v, LOG);
    assert_field(&owner, &mut v, LOG);
    v.simulate_input("Value: {one}");

    click(&mut v, SUSPEND);
    assert_eq!(v.debug_bounds(PANEL), Some(panel));
    assert_eq!(v.debug_bounds(LOG), Some(log));
    assert!(v.debug_bounds(DISABLED_LOG).is_some());
    click(&mut v, LOG);
    assert!(owner.read_with(&v, |view, _| view.text_target().is_none()));

    click(&mut v, SUSPEND);
    click(&mut v, LOG);
    assert_eq!(field(&owner, &v), "Value: {one}");
}

#[gpui::test]
fn remove_deletes_the_breakpoint_and_closes(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_input("draft");
    click(&mut v, REMOVE);
    assert!(lines(&owner, &v).is_empty());
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn enter_activates_remove_and_discards_the_draft(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_input("draft");
    v.simulate_keystrokes("tab tab enter");
    draw(&mut v);
    assert!(lines(&owner, &v).is_empty());
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn enter_toggles_the_focused_checkbox_without_closing(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_keystrokes("shift-tab shift-tab enter");
    draw(&mut v);
    assert!(v.debug_bounds(PANEL).is_some());
    assert!(lines(&owner, &v)[0].enabled);
    v.simulate_keystrokes("escape");
    assert!(!lines(&owner, &v)[0].enabled);
}

#[gpui::test]
fn the_popover_flips_above_near_the_bottom_edge(cx: &mut TestAppContext) {
    let source = "const value = 1;\n".repeat(100);
    let (_tmp, owner, mut v) = setup(cx, source.as_bytes());
    draw(&mut v);
    let row = owner.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .visible
            .end
            - 2
    });
    let (disc, _) = geometry(&owner, &mut v, row);
    toggle(&owner, &mut v, row);
    open(&owner, &mut v, row);
    assert!(v.debug_bounds(PANEL).unwrap().bottom() < disc.origin.y);
}

#[gpui::test]
fn the_popover_follows_its_row_and_closes_when_the_row_is_deleted(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 1);
    open(&owner, &mut v, 1);
    let before = v.debug_bounds(PANEL).unwrap().origin.y;
    let replace = |v: &mut VisualTestContext, change: Change| {
        owner.update(v, |view, cx| {
            let selections = view.documents.active().unwrap().selections.clone();
            let tx = Transaction::new(vec![change], selections.clone(), selections);
            view.apply_editor_transaction(tx, EditKind::Isolated, cx);
        });
        draw(v);
    };
    replace(&mut v, Change::new(0..0, "\n"));
    assert_eq!(lines(&owner, &v)[0].row, 2);
    assert!(v.debug_bounds(PANEL).unwrap().origin.y > before);
    replace(&mut v, Change::new(16..31, ""));
    assert!(lines(&owner, &v).is_empty());
    assert!(v.debug_bounds(PANEL).is_none());
    assert!(owner.read_with(&v, |view, _| view.editor_focused()));
}

#[gpui::test]
fn a_dismissing_click_on_another_disc_does_not_toggle_it(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 0);
    toggle(&owner, &mut v, 2);
    open(&owner, &mut v, 2);
    v.simulate_input("three > 0");
    gutter_press(&owner, &mut v, 0, MouseButton::Left, Modifiers::default());
    let stored = lines(&owner, &v);
    assert_eq!(
        stored.iter().map(|line| line.row).collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(stored[1].options.condition.as_deref(), Some("three > 0"));
    assert!(v.debug_bounds(PANEL).is_none());
}

#[gpui::test]
fn editor_commands_do_not_reach_the_document_while_a_field_is_focused(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    let doc_state = |v: &VisualTestContext| {
        owner.read_with(v, |view, _| {
            let doc = view.documents.active().unwrap();
            (
                doc.version,
                doc.selections.clone(),
                doc.breakpoints.rows().to_vec(),
            )
        })
    };
    let before = doc_state(&v);
    v.simulate_input("abc");
    v.simulate_keystrokes("backspace");
    assert_eq!(field(&owner, &v), "ab");
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("x");
    assert_eq!(field(&owner, &v), "x");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(field(&owner, &v), "ab");
    v.simulate_keystrokes("cmd-f8");
    draw(&mut v);
    assert_eq!(doc_state(&v), before);
}

fn in_each_field(
    cx: &mut TestAppContext,
    mut check: impl FnMut(&Entity<Foundation>, &mut VisualTestContext, &'static str),
) {
    for selector in [CONDITION, HIT, LOG] {
        let (_tmp, owner, mut v) = edit(cx);
        if selector == LOG {
            click(&mut v, SUSPEND);
        }
        click(&mut v, selector);
        assert_field(&owner, &mut v, selector);
        check(&owner, &mut v, selector);
    }
}

#[gpui::test]
fn the_condition_field_shows_telex_marked_text(cx: &mut TestAppContext) {
    in_each_field(cx, |owner, v, _| {
        telex(owner, v);
        v.update(|window, app| {
            owner.update(app, |view, cx| {
                let input = view.text_target().unwrap();
                assert_eq!(input.visible_snapshot().0.serialize(), "tiếng");
                assert_eq!(input.buffer.serialize(), "");
                let mark = view.marked_text_range(window, cx).unwrap();
                let bounds = view
                    .bounds_for_range(mark, view.input.line_bounds.unwrap(), window, cx)
                    .unwrap();
                let a = cx.global::<ThemeAdapter>();
                let hairline = length(a.scales.border.hairline);
                let underline = Bounds::new(
                    point(bounds.origin.x, bounds.bottom() - hairline),
                    size(bounds.size.width, hairline),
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
    });
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_and_keeps_the_popover_open(cx: &mut TestAppContext) {
    in_each_field(cx, |owner, v, _| {
        telex(owner, v);
        v.simulate_keystrokes("enter");
        draw(v);
        assert_eq!(field(owner, v), "tiếng");
        assert!(owner.read_with(v, |view, _| view.input_composition().is_none()));
        assert!(v.debug_bounds(PANEL).is_some());
        assert_eq!(lines(owner, v)[0].options, Options::default());
    });
}

#[gpui::test]
fn escape_while_composing_cancels_the_mark_only(cx: &mut TestAppContext) {
    in_each_field(cx, |owner, v, _| {
        v.simulate_input("before ");
        telex(owner, v);
        v.simulate_keystrokes("escape");
        draw(v);
        assert_eq!(field(owner, v), "before ");
        assert!(owner.read_with(v, |view, _| view.input_composition().is_none()));
        assert!(v.debug_bounds(PANEL).is_some());
        assert_eq!(lines(owner, v)[0].options, Options::default());
    });
}

#[gpui::test]
fn tab_while_composing_commits_the_mark_and_keeps_focus(cx: &mut TestAppContext) {
    in_each_field(cx, |owner, v, selector| {
        telex(owner, v);
        v.simulate_keystrokes("tab");
        draw(v);
        assert_eq!(field(owner, v), "tiếng");
        assert!(owner.read_with(v, |view, _| view.input_composition().is_none()));
        assert_field(owner, v, selector);
    });
}

#[gpui::test]
fn popover_ime_bounds_follow_the_focused_field(cx: &mut TestAppContext) {
    in_each_field(cx, |owner, v, selector| {
        telex(owner, v);
        let field = v.debug_bounds(selector).unwrap();
        v.update(|window, app| {
            owner.update(app, |view, cx| {
                let mark = view.marked_text_range(window, cx).unwrap();
                assert_eq!(mark, 0..5);
                let candidate = view.bounds_for_range(mark, field, window, cx).unwrap();
                assert!(field.contains(&candidate.center()));
            });
        });
    });
}

#[gpui::test]
fn a_gutter_right_click_while_composing_in_the_editor_commits_the_mark_once(
    cx: &mut TestAppContext,
) {
    let (_tmp, owner, mut v) = setup(cx, SOURCE);
    toggle(&owner, &mut v, 1);
    let disc = geometry(&owner, &mut v, 1).0;
    let version = owner.read_with(&v, |view, _| view.documents.active().unwrap().version);
    telex(&owner, &mut v);
    press(
        &mut v,
        disc.center(),
        MouseButton::Right,
        Modifiers::default(),
    );
    assert_field(&owner, &mut v, CONDITION);
    assert_eq!(field(&owner, &v), "");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.version, version + 1);
        assert!(view.composition().is_none());
        assert!(
            doc.buffer
                .as_ref()
                .unwrap()
                .serialize()
                .starts_with("tiếngconst")
        );
    });
}

#[gpui::test]
fn typing_in_the_editor_leaves_an_unfocused_popover_field_alone(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v) = edit(cx);
    v.simulate_input("one");
    let (disc, _) = geometry(&owner, &mut v, 0);
    let x = v.debug_bounds(PANEL).unwrap().right();
    press(
        &mut v,
        point(x, disc.center().y),
        MouseButton::Left,
        Modifiers::default(),
    );
    v.simulate_input(" // source");
    assert!(state(&owner, &v).0.contains(" // source"));
    assert_eq!(
        lines(&owner, &v)[0].options.condition.as_deref(),
        Some("one")
    );
}

fn arrange_scene(
    cx: &mut TestAppContext,
    appearance: Appearance,
    name: &str,
) -> (
    tempfile::TempDir,
    Entity<Foundation>,
    VisualTestContext,
    BreakpointScene,
) {
    use crate::breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE};
    let scene = crate::state::scenes::find(name).expect(name);
    let [Step::ShowShell, Step::Breakpoints(kind)] = scene.steps else {
        panic!("unexpected steps for {name}");
    };
    let (tmp, owner, mut v) = setup(cx, b"");
    let root = tmp.path().canonicalize().unwrap();
    std::fs::write(root.join(KINDS_FILE), KINDS_SOURCE).unwrap();
    cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
    for _ in 0..4 {
        v.update(|window, app| {
            owner.update(app, |view, cx| {
                if !view.breakpoint_scene_ready(*kind) {
                    view.arrange_breakpoint_scene(*kind, &root, window, cx);
                }
            });
        });
        draw(&mut v);
    }
    (tmp, owner, v, *kind)
}

#[gpui::test]
fn an_adapter_message_shows_as_a_warning_row(cx: &mut TestAppContext) {
    let (_tmp, owner, mut v, kind) =
        arrange_scene(cx, Appearance::Dark, "breakpoint-popover-unsupported");
    assert!(owner.read_with(&v, |view, _| view.breakpoint_scene_ready(kind)));
    assert!(v.debug_bounds(WARNING).is_some());
}

#[gpui::test]
fn the_popover_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (name, focused, marked, warning) in [
            ("breakpoint-popover", CONDITION, false, false),
            ("breakpoint-popover-logpoint", LOG, false, false),
            ("breakpoint-popover-telex", CONDITION, true, false),
            ("breakpoint-popover-unsupported", CONDITION, false, true),
        ] {
            let (_tmp, owner, mut v, kind) = arrange_scene(cx, appearance, name);
            assert!(
                owner.read_with(&v, |view, _| view.breakpoint_scene_ready(kind)),
                "{name}"
            );
            assert!(v.debug_bounds(PANEL).is_some());
            assert_field(&owner, &mut v, focused);
            assert_eq!(v.debug_bounds(WARNING).is_some(), warning);
            assert_eq!(
                owner.read_with(&v, |view, _| view.input_composition().is_some()),
                marked
            );
        }
    }
}
