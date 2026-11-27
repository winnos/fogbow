use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

use gpui::{
    Bounds, Entity, EntityInputHandler, Modifiers, MouseButton, PaintQuad, Pixels, Point,
    TestAppContext, VisualTestContext, point,
};

use crate::{
    foundation::Foundation,
    git_gutter_tests::{self, SOURCE},
    input::tests::{setup, state},
    state::{
        breakpoints::{BreakpointKind, BreakpointLook, Options},
        diagnostics::{Diagnostic, Severity},
        scenes::DebugScene,
    },
    theme_adapter::{ThemeAdapter, length},
};

#[derive(Clone, Copy)]
struct GutterRow {
    numbers: Bounds<Pixels>,
    number_right: Pixels,
    strip: Bounds<Pixels>,
    text_left: Pixels,
    chevron: bool,
}

enum GlyphPrimitive {
    Quad(PaintQuad),
    Path(Bounds<Pixels>),
}

impl GlyphPrimitive {
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Quad(quad) => quad.bounds,
            Self::Path(bounds) => *bounds,
        }
    }
}

#[derive(Default)]
struct Paint {
    rows: BTreeMap<usize, GutterRow>,
    breakpoints: BTreeMap<usize, BreakpointLook>,
    kinds: BTreeMap<usize, BreakpointKind>,
    primitives: BTreeMap<usize, Vec<GlyphPrimitive>>,
    discs: BTreeMap<usize, Bounds<Pixels>>,
    arrows: BTreeMap<usize, (Bounds<Pixels>, Option<Bounds<Pixels>>)>,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_gutter_row(
    row: usize,
    numbers: Bounds<Pixels>,
    number_right: Pixels,
    strip: Bounds<Pixels>,
    text_left: Pixels,
    chevron: bool,
) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.rows.insert(
                row,
                GutterRow {
                    numbers,
                    number_right,
                    strip,
                    text_left,
                    chevron,
                },
            );
        }
    });
}

pub(crate) fn observe_breakpoint(
    row: usize,
    look: BreakpointLook,
    kind: BreakpointKind,
    disc: Bounds<Pixels>,
) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.breakpoints.insert(row, look);
            paint.kinds.insert(row, kind);
            paint.discs.insert(row, disc);
        }
    });
}

pub(crate) fn observe_quad(row: usize, quad: &PaintQuad) {
    observe_primitive(row, GlyphPrimitive::Quad(quad.clone()));
}

pub(crate) fn observe_path(row: usize, bounds: Bounds<Pixels>) {
    observe_primitive(row, GlyphPrimitive::Path(bounds));
}

fn observe_primitive(row: usize, primitive: GlyphPrimitive) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.primitives.entry(row).or_default().push(primitive);
        }
    });
}

pub(crate) fn observe_paused_arrow(row: usize, bounds: Bounds<Pixels>) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint
                .arrows
                .insert(row, (bounds, paint.discs.get(&row).copied()));
        }
    });
}

fn paint(visual: &mut VisualTestContext) -> Paint {
    PAINT.with(|paint| paint.replace(Some(Paint::default())));
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    PAINT.with(|paint| paint.take().unwrap())
}

fn rows(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<(usize, bool)> {
    owner.read_with(visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .breakpoints
            .rows()
            .iter()
            .map(|line| (line.row, line.enabled))
            .collect()
    })
}

fn click(
    visual: &mut VisualTestContext,
    at: Point<Pixels>,
    button: MouseButton,
    modifiers: Modifiers,
) {
    visual.simulate_mouse_down(at, button, modifiers);
    visual.simulate_mouse_up(at, button, modifiers);
    visual.run_until_parked();
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
    });
}

#[gpui::test]
fn the_chevron_strip_is_unchanged_with_a_breakpoint_a_diagnostic_and_a_change_on_one_row(
    cx: &mut TestAppContext,
) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = Arc::new(vec![Diagnostic {
            server: tempest_lsp::lifecycle::ServerId(1),
            range: 9..10,
            severity: Severity::Error,
            unnecessary: false,
            deprecated: false,
            source: None,
            code: None,
            message: "Invalid name".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    let marker = git_gutter_tests::marker_center(&mut visual, 0);
    let before = paint(&mut visual).rows[&0];
    let at = point(before.numbers.origin.x + length(1.), marker.y);
    git_gutter_tests::click(&mut visual, at);
    let after = paint(&mut visual);
    assert_eq!(after.breakpoints.get(&0), Some(&BreakpointLook::Solid));
    let row = after.rows[&0];
    assert!(before.chevron && row.chevron);
    assert_eq!(row.strip, before.strip);
    visual.update(|_, app| {
        let pad = length(app.global::<ThemeAdapter>().scales.metric.gutter_pad_right);
        assert_eq!(row.strip.origin.x - row.text_left, -pad);
        assert_eq!(row.strip.size.width, pad);
        assert_eq!(row.strip.size.height, row.numbers.size.height);
    });
}

#[gpui::test]
fn git_extension_wins_over_the_breakpoint_in_a_non_test_file(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let number = paint(&mut visual).rows[&0].numbers;
    let at = point(number.right() - length(1.), number.center().y);
    git_gutter_tests::click(&mut visual, at);
    assert!(rows(&owner, &visual).is_empty());
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_some()));
}

#[gpui::test]
fn a_press_on_the_number_column_toggles_a_breakpoint_and_nothing_else(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.select_at(SOURCE.find("below").unwrap(), false, false, cx)
    });
    let before = state(&owner, &visual);
    let at = paint(&mut visual).rows[&0].numbers.center();
    git_gutter_tests::click(&mut visual, at);
    assert_eq!(rows(&owner, &visual), [(0, true)]);
    assert_eq!(state(&owner, &visual), before);
    owner.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .folds
                .iter()
                .next()
                .is_none()
        );
        assert!(view.hunk_popup.is_none() && !view.editor_menu_visible() && view.popup.is_none());
    });
    git_gutter_tests::click(&mut visual, at);
    assert!(rows(&owner, &visual).is_empty());
}

#[gpui::test]
fn an_option_press_toggles_enabled_only(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let at = paint(&mut visual).rows[&0].numbers.center();
    click(&mut visual, at, MouseButton::Left, Modifiers::alt());
    assert!(rows(&owner, &visual).is_empty());
    git_gutter_tests::click(&mut visual, at);
    click(&mut visual, at, MouseButton::Left, Modifiers::alt());
    assert_eq!(rows(&owner, &visual), [(0, false)]);
    assert_eq!(
        paint(&mut visual).breakpoints.get(&0),
        Some(&BreakpointLook::Muted)
    );
    click(&mut visual, at, MouseButton::Left, Modifiers::alt());
    assert!(rows(&owner, &visual)[0].1);
}

#[gpui::test]
fn a_right_press_on_the_number_column_opens_the_editor_menu(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let at = paint(&mut visual).rows[&0].numbers.center();
    for (button, modifiers) in [
        (MouseButton::Right, Modifiers::default()),
        (MouseButton::Left, Modifiers::control()),
    ] {
        visual.simulate_mouse_down(at, button, modifiers);
        visual.run_until_parked();
        assert!(
            owner.read_with(&visual, |view, _| view.editor_menu_visible()),
            "editor menu did not open for {button:?} with {modifiers:?}"
        );
        assert!(rows(&owner, &visual).is_empty());
        visual.simulate_keystrokes("escape");
        visual.simulate_mouse_up(at, button, modifiers);
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(100));
        visual.run_until_parked();
    }
}

#[gpui::test]
fn line_numbers_keep_their_right_edge_with_breakpoints(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let before = paint(&mut visual).rows[&0].number_right;
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(0, cx));
    let observed = paint(&mut visual);
    let marker = git_gutter_tests::marker_center(&mut visual, 0);
    let lane_width = visual.update(|_, app| {
        length(
            app.global::<ThemeAdapter>()
                .scales
                .metric
                .gutter_change_lane,
        )
    });
    assert_eq!(observed.breakpoints.get(&0), Some(&BreakpointLook::Solid));
    assert_eq!(observed.rows[&0].number_right, before);
    assert_eq!(before, marker.x - lane_width / 2.);
}

#[gpui::test]
fn ime_bounds_and_click_x_match_the_text_origin_after_the_lanes_refactor(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    for text in ["tiế", "tiếng"] {
        mark(&owner, &mut visual, text);
    }
    let row = paint(&mut visual).rows[&0];
    visual.update(|window, app| {
        owner.read_with(app, |view, cx| {
            assert_eq!(view.composition().unwrap().text, "tiếng");
            let (_, bounds) = view.input.bounds.unwrap();
            let ime = view.input_range_bounds(0..5, bounds, window, cx).unwrap();
            assert_eq!(ime.origin.x, row.text_left);
            assert_eq!(
                view.input_index_at(point(row.text_left, ime.center().y), window, cx),
                Some(0)
            );
            assert_eq!(
                view.input_index_at(point(ime.right(), ime.center().y), window, cx),
                Some(5)
            );
        });
    });
    visual.update(|window, app| owner.update(app, |view, cx| view.unmark_text(window, cx)));
    assert_eq!(state(&owner, &visual).0, format!("tiếng{SOURCE}"));
}

#[gpui::test]
fn a_folded_header_keeps_its_breakpoint_and_hidden_rows_paint_none(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.toggle_breakpoint_at(0, cx);
        view.toggle_breakpoint_at(1, cx);
    });
    assert_eq!(paint(&mut visual).breakpoints.len(), 2);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let folded = paint(&mut visual);
    assert!(folded.rows[&0].chevron);
    assert_eq!(
        folded.breakpoints.into_iter().collect::<Vec<_>>(),
        [(0, BreakpointLook::Solid)]
    );
    assert_eq!(rows(&owner, &visual).len(), 2);
}

#[gpui::test]
fn cmd_f8_toggles_at_the_caret(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.select_at(SOURCE.find("body").unwrap(), false, false, cx)
    });
    visual.run_until_parked();
    visual.simulate_keystrokes("cmd-f8");
    assert_eq!(rows(&owner, &visual), [(1, true)]);
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.dispatch_action(Box::new(crate::actions::ToggleBreakpointEnabled), cx)
    });
    assert_eq!(rows(&owner, &visual), [(1, false)]);
    visual.simulate_keystrokes("cmd-f8");
    assert!(rows(&owner, &visual).is_empty());
}

#[gpui::test]
fn a_breakpoint_toggle_commits_a_telex_composition_first(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    mark(&owner, &mut visual, "tiếng");
    let at = paint(&mut visual).rows[&1].numbers.center();
    git_gutter_tests::click(&mut visual, at);
    assert!(owner.read_with(&visual, |view, _| view.composition().is_none()));
    assert_eq!(state(&owner, &visual).0, format!("tiếng{SOURCE}"));
    assert_eq!(rows(&owner, &visual), [(1, true)]);
}

#[gpui::test]
fn breakpoints_survive_close_and_reopen(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let root = temp.path().canonicalize().unwrap();
    owner.update(&mut visual, |view, cx| {
        view.open_project(root.clone(), cx);
        view.toggle_breakpoint_at(0, cx);
        view.toggle_breakpoint_at(2, cx);
        view.toggle_breakpoint_enabled_at(2, cx);
        view.close_document(view.documents.active.unwrap(), cx);
    });
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.tabs.is_empty());
        assert_eq!(view.breakpoint_sources(), [(root.join("a.ts"), vec![1])]);
    });
    owner.update(&mut visual, |view, cx| {
        view.open_document(root.join("a.ts"), cx)
    });
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(0, true), (2, false),]);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.breakpoints.parked().count(), 0)
    });
}

#[gpui::test]
fn typing_above_a_breakpoint_moves_its_disc(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(1, cx));
    assert_eq!(
        paint(&mut visual).breakpoints.get(&1),
        Some(&BreakpointLook::Solid)
    );
    visual.simulate_keystrokes("enter");
    let painted = paint(&mut visual).breakpoints;
    assert!(!painted.contains_key(&1));
    assert_eq!(painted.get(&2), Some(&BreakpointLook::Solid));
}

#[gpui::test]
fn a_breakpoint_press_after_horizontal_scroll_toggles_the_pressed_row(cx: &mut TestAppContext) {
    let text = format!("const {} = 0;\nbelow();\n", "a".repeat(10_000));
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    paint(&mut visual);
    owner.update(&mut visual, |view, cx| view.scroll_editor(300., 0., cx));
    let at = paint(&mut visual).rows[&1].numbers.center();
    assert!(owner.read_with(&visual, |view, _| {
        view.documents.active().unwrap().viewport.borrow().x >= 300.
    }));
    git_gutter_tests::click(&mut visual, at);
    assert_eq!(rows(&owner, &visual), [(1, true)]);
}

#[gpui::test]
fn every_debug_scene_arranges_and_becomes_ready(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(
        root.join("server.js"),
        "function configure() {\n  const retries = 3;\n  return { retries };\n}\n\nconfigure();\n",
    )
    .unwrap();
    for kind in [DebugScene::GutterBreakpoints] {
        for _ in 0..3 {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    if !view.debug_scene_ready(kind) {
                        view.arrange_debug_scene(kind, &root, window, cx);
                    }
                });
            });
            visual.run_until_parked();
        }
        assert!(owner.read_with(&visual, |view, _| view.debug_scene_ready(kind)));
        let painted = paint(&mut visual);
        assert_eq!(painted.breakpoints.get(&0), Some(&BreakpointLook::Solid));
        assert_eq!(painted.breakpoints.get(&5), Some(&BreakpointLook::Muted));
        assert!(painted.rows[&0].chevron);
        for row in [0, 5] {
            assert_eq!(
                painted.discs[&row].center(),
                painted.rows[&row].numbers.center()
            );
        }
    }
}

#[gpui::test]
fn breakpoint_sources_follow_a_rename_and_stay_inside_the_project(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let root = temp.path().canonicalize().unwrap();
    let old = root.join("a.ts");
    let new = root.join("renamed.ts");
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().canonicalize().unwrap().join("outside.ts");
    std::fs::write(&outside, SOURCE).unwrap();

    owner.update(&mut visual, |view, cx| {
        view.open_project(root.clone(), cx);
        view.toggle_breakpoint_at(1, cx);
        view.close_document(view.documents.active.unwrap(), cx);
        view.open_document(outside.clone(), cx);
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        view.toggle_breakpoint_at(0, cx);
        assert_eq!(view.breakpoint_sources(), [(old.clone(), vec![2])]);
        let tree = view.project.as_ref().unwrap();
        tree.update(cx, |tree, cx| assert!(tree.request_context_path(&old, cx)));
    });
    visual.run_until_parked();
    visual.update(|window, app| {
        window.dispatch_action(Box::new(crate::actions::Rename), app);
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let input = view.line_input.as_mut().expect("rename input");
        input.buffer = tempest_text::Buffer::new("renamed.ts");
        input.selections = tempest_text::SelectionSet::caret(0);
        view.submit_tree_edit(false, cx);
    });
    visual.run_until_parked();

    assert!(!old.exists() && new.is_file());
    assert_eq!(
        owner.read_with(&visual, |view, _| view.breakpoint_sources()),
        [(new.clone(), vec![2])]
    );
    owner.update(&mut visual, |view, cx| view.open_document(new, cx));
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(1, true)]);
}

fn breakpoint_reply(
    view: &mut Foundation,
    path: &std::path::Path,
    session: tempest_dap::SessionId,
    resolved: u32,
    verified: bool,
    cx: &mut gpui::Context<Foundation>,
) {
    view.debug_inject(
        tempest_dap::SessionEvent::Breakpoints {
            session,
            source: path.to_owned(),
            breakpoints: vec![tempest_dap::protocol::Breakpoint {
                id: Some(101),
                verified,
                line: Some(resolved),
                message: None,
                source: None,
            }],
        },
        cx,
    );
}

#[gpui::test]
fn breakpoints_show_a_ring_until_verified_then_a_disc(cx: &mut TestAppContext) {
    use crate::debug_tests::{launch, node_fixture};
    use tempest_dap::SessionId;
    let fixture = node_fixture(cx, true);
    let path = fixture.project.join("app.js");
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.toggle_breakpoint_at(1, cx));
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert_eq!(paint(&mut visual).breakpoints[&1], BreakpointLook::Ring);
    owner.update(&mut visual, |view, cx| {
        breakpoint_reply(view, &path, SessionId::ROOT, 2, false, cx)
    });
    assert_eq!(paint(&mut visual).breakpoints[&1], BreakpointLook::Ring);
    owner.update(&mut visual, |view, cx| {
        breakpoint_reply(view, &path, SessionId::ROOT, 2, true, cx)
    });
    assert_eq!(paint(&mut visual).breakpoints[&1], BreakpointLook::Solid);
}

#[gpui::test]
fn a_breakpoint_verified_only_in_a_child_session_shows_a_disc(cx: &mut TestAppContext) {
    use crate::debug_tests::{launch, node_fixture};
    use tempest_dap::{SessionEvent, SessionId};
    let fixture = node_fixture(cx, true);
    let path = fixture.project.join("app.js");
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.toggle_breakpoint_at(1, cx));
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let child = SessionId(2);
    owner.update(&mut visual, |view, cx| {
        breakpoint_reply(view, &path, SessionId::ROOT, 2, false, cx);
        view.debug_inject(
            SessionEvent::ChildStarted {
                session: child,
                parent: SessionId::ROOT,
                name: "child".into(),
            },
            cx,
        );
        breakpoint_reply(view, &path, child, 3, true, cx);
    });
    assert_eq!(paint(&mut visual).breakpoints[&1], BreakpointLook::Solid);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.debug.controller.resolved_line(&path, 0), Some(3))
    });
    owner.update(&mut visual, |view, cx| {
        view.debug_inject(SessionEvent::ChildEnded { session: child }, cx)
    });
    assert_eq!(paint(&mut visual).breakpoints[&1], BreakpointLook::Ring);
}

#[gpui::test]
fn verification_follows_each_breakpoint_when_adjacent_rows_move(cx: &mut TestAppContext) {
    use crate::{
        debug_tests::{launch, node_fixture},
        state::debug::{DebugCommand, DebugReply},
    };
    use tempest_dap::{SessionEvent, SessionId, protocol::Breakpoint};

    let fixture = node_fixture(cx, true);
    let path = fixture.project.join("app.js");
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        view.toggle_breakpoint_at(2, cx);
    });
    launch(&fixture, cx);
    let confirmation = |line, verified| Breakpoint {
        id: None,
        verified,
        line: Some(line),
        message: None,
        source: None,
    };
    owner.update(cx, |view, cx| {
        view.debug_reply(DebugReply::Started, cx);
        view.debug_inject(
            SessionEvent::Breakpoints {
                session: SessionId::ROOT,
                source: path.clone(),
                breakpoints: vec![confirmation(2, false), confirmation(8, true)],
            },
            cx,
        );
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert_eq!(paint(&mut visual).breakpoints[&2], BreakpointLook::Solid);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(0, false, false, cx);
        });
    });
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(rows(&owner, &visual), [(2, true), (3, true)]);
    let shifted = paint(&mut visual);
    let tooltip = |row: Bounds<Pixels>, visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            let center = row.center();
            view.tooltips
                .target_at(center.x.into(), center.y.into())
                .and_then(|id| view.tooltips.content_for(&id))
                .map(|contents| contents.lines().join("\n"))
        })
    };
    assert_ne!(
        tooltip(shifted.rows[&2].numbers, &visual).as_deref(),
        Some("Breakpoint resolved to line 8"),
        "the moved first breakpoint inherited the second breakpoint's confirmation",
    );
    assert_eq!(shifted.breakpoints[&2], BreakpointLook::Ring);
    assert_eq!(shifted.breakpoints[&3], BreakpointLook::Solid);
    assert_eq!(
        tooltip(shifted.rows[&3].numbers, &visual).as_deref(),
        Some("Breakpoint resolved to line 8"),
    );
    owner.update(&mut visual, |view, cx| {
        let Some(DebugCommand::SetBreakpoints {
            revision,
            breakpoints,
            ..
        }) = view.debug_commands().last()
        else {
            panic!("expected a live breakpoint update");
        };
        assert!(breakpoints.iter().map(|bp| bp.line).eq([3, 4]));
        view.debug_inject(
            SessionEvent::BreakpointsRevision {
                session: SessionId::ROOT,
                source: path,
                revision: *revision,
                breakpoints: vec![confirmation(7, true), confirmation(4, false)],
            },
            cx,
        );
    });
    let confirmed = paint(&mut visual);
    assert_eq!(confirmed.breakpoints[&2], BreakpointLook::Solid);
    assert_eq!(confirmed.breakpoints[&3], BreakpointLook::Ring);
    assert_eq!(
        tooltip(confirmed.rows[&2].numbers, &visual).as_deref(),
        Some("Breakpoint resolved to line 7"),
    );
}

#[gpui::test]
fn a_resolved_line_shows_in_the_row_tooltip(cx: &mut TestAppContext) {
    use crate::debug_tests::{launch, node_fixture};
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.toggle_breakpoint_at(1, cx));
    launch(&fixture, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    owner.update(&mut visual, |view, cx| {
        breakpoint_reply(
            view,
            &fixture.project.join("app.js"),
            tempest_dap::SessionId::ROOT,
            3,
            true,
            cx,
        );
    });
    let row = paint(&mut visual).rows[&1].numbers;
    owner.read_with(&visual, |view, _| {
        let center = row.center();
        let id = view
            .tooltips
            .target_at(center.x.into(), center.y.into())
            .unwrap();
        assert_eq!(id, "breakpoint-row-1");
        assert_eq!(
            view.tooltips.content_for(&id).unwrap().lines(),
            ["Breakpoint resolved to line 3"]
        );
    });
}

#[gpui::test]
fn the_arrow_paints_above_the_disc_on_a_breakpoint_row(cx: &mut TestAppContext) {
    use crate::debug_tests::{frames_at, launch, node_fixture, stopped};
    let fixture = node_fixture(cx, true);
    let path = fixture.project.join("app.js");
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.toggle_breakpoint_at(1, cx));
    launch(&fixture, cx);
    owner.update(cx, |view, cx| {
        stopped(view, cx);
        breakpoint_reply(view, &path, tempest_dap::SessionId::ROOT, 2, true, cx);
        frames_at(view, &path, 2, cx);
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let painted = paint(&mut visual);
    assert_eq!(painted.breakpoints[&1], BreakpointLook::Solid);
    let (arrow, under) = painted.arrows[&1];
    let disc = under.expect("disc painted before arrow");
    assert_eq!(disc.center(), arrow.center());
    assert_eq!(disc.center(), painted.rows[&1].numbers.center());
}

#[gpui::test]
fn the_paused_line_scene_shows_a_ring_and_a_verified_disc_in_both_themes(cx: &mut TestAppContext) {
    use crate::{debug_tests::node_fixture, state::theme::Appearance};
    for appearance in [Appearance::Dark, Appearance::Light] {
        let fixture = node_fixture(cx, true);
        let owner = fixture.view(cx);
        std::fs::write(fixture.project.join("server.js"), SOURCE).unwrap();
        cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let kind = DebugScene::PausedLine;
        for _ in 0..3 {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    if !view.debug_scene_ready(kind) {
                        view.arrange_debug_scene(kind, &fixture.project, window, cx);
                    }
                })
            });
            visual.run_until_parked();
        }
        assert!(owner.read_with(&visual, |view, _| view.debug_scene_ready(kind)));
        let painted = paint(&mut visual);
        assert_eq!(painted.breakpoints[&1], BreakpointLook::Ring);
        assert_eq!(painted.breakpoints[&2], BreakpointLook::Solid);
        assert!(painted.arrows[&2].1.is_some());
    }
}

#[gpui::test]
fn presses_around_a_fold_toggle_buffer_rows_and_a_hidden_breakpoint_returns_on_unfold(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(1, cx));
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let folded = paint(&mut visual);
    assert!(folded.rows[&0].chevron);
    assert!(!folded.rows.contains_key(&1));
    click(
        &mut visual,
        folded.rows[&3].numbers.center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    click(
        &mut visual,
        folded.rows[&0].numbers.center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(
        rows(&owner, &visual)
            .iter()
            .map(|(row, _)| *row)
            .collect::<Vec<_>>(),
        [0, 1, 3]
    );
    assert!(paint(&mut visual).rows[&0].chevron);
    visual.simulate_keystrokes("alt-cmd-]");
    visual.run_until_parked();
    assert_eq!(
        paint(&mut visual)
            .breakpoints
            .into_iter()
            .collect::<Vec<_>>(),
        [
            (0, BreakpointLook::Solid),
            (1, BreakpointLook::Solid),
            (3, BreakpointLook::Solid)
        ]
    );
}

#[gpui::test]
fn undo_and_redo_in_the_editor_move_the_disc_back_and_forth(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(1, cx));
    let painted_rows =
        |visual: &mut VisualTestContext| paint(visual).breakpoints.into_keys().collect::<Vec<_>>();
    visual.simulate_keystrokes("enter");
    assert_eq!(painted_rows(&mut visual), [2]);
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &visual).0, SOURCE);
    assert_eq!(painted_rows(&mut visual), [1]);
    visual.simulate_keystrokes("cmd-shift-z");
    assert_eq!(painted_rows(&mut visual), [2]);
}

#[gpui::test]
fn a_breakpoint_disc_and_git_bar_on_the_same_row_have_distinct_targets(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(0, cx));
    let disc = paint(&mut visual).discs[&0].center();
    let git = git_gutter_tests::marker_center(&mut visual, 0);

    git_gutter_tests::click(&mut visual, disc);
    assert!(
        rows(&owner, &visual).is_empty(),
        "disc click should remove the breakpoint"
    );
    owner.read_with(&visual, |view, _| assert!(view.hunk_popup.is_none()));

    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(0, cx));
    git_gutter_tests::click(&mut visual, git);
    owner.read_with(&visual, |view, _| {
        assert!(
            view.hunk_popup
                .as_ref()
                .is_some_and(|popup| popup.press.row == 0)
        );
    });
    assert_eq!(rows(&owner, &visual).len(), 1);
}

#[gpui::test]
fn options_survive_close_and_reopen(cx: &mut TestAppContext) {
    use crate::state::breakpoints::Options;
    use tempest_dap::protocol::SourceBreakpoint;

    let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("a.ts");
    let options = Options {
        condition: Some("ready".into()),
        hit_condition: Some("2".into()),
        log_message: Some("hit {value}".into()),
    };
    let expected = SourceBreakpoint {
        line: 2,
        condition: options.condition.clone(),
        hit_condition: options.hit_condition.clone(),
        log_message: options.log_message.clone(),
    };
    owner.update(&mut visual, |view, cx| {
        view.open_project(root, cx);
        view.toggle_breakpoint_at(1, cx);
        let id = view.documents.active.unwrap();
        let lines = &mut view.documents.get_mut(id).unwrap().breakpoints;
        lines.set_options(1, options.clone());
        view.close_document(id, cx);
    });
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.breakpoint_requests(),
            [(path.clone(), vec![expected.clone()])]
        );
    });
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let row = view.documents.active().unwrap().breakpoints.at(1).unwrap();
        assert_eq!(row.options, options);
        assert!(row.enabled);
        assert_eq!(view.breakpoint_requests(), [(path, vec![expected])]);
    });
}

fn set_gutter_options(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    owner.update(visual, |view, cx| {
        for row in 0..3 {
            view.toggle_breakpoint_at(row, cx);
        }
        let id = view.documents.active.unwrap();
        let lines = &mut view.documents.get_mut(id).unwrap().breakpoints;
        lines.set_options(
            1,
            Options {
                hit_condition: Some("3".into()),
                ..Options::default()
            },
        );
        lines.set_options(
            2,
            Options {
                condition: Some("ready".into()),
                log_message: Some("value {ready}".into()),
                ..Options::default()
            },
        );
    });
}

#[gpui::test]
fn the_glyph_kind_follows_the_breakpoint_options(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    set_gutter_options(&owner, &mut visual);
    let painted = paint(&mut visual);
    assert_eq!(
        painted.kinds.into_iter().collect::<Vec<_>>(),
        [
            (0, BreakpointKind::Line),
            (1, BreakpointKind::Conditional),
            (2, BreakpointKind::Logpoint)
        ]
    );
}

#[gpui::test]
fn every_glyph_stays_inside_the_disc_bounds(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    set_gutter_options(&owner, &mut visual);
    let painted = paint(&mut visual);
    assert!(matches!(
        &painted.primitives[&0][..],
        [GlyphPrimitive::Quad(_)]
    ));
    assert!(matches!(
        &painted.primitives[&1][..],
        [
            GlyphPrimitive::Quad(_),
            GlyphPrimitive::Quad(_),
            GlyphPrimitive::Quad(_)
        ]
    ));
    assert!(matches!(
        &painted.primitives[&2][..],
        [GlyphPrimitive::Path(_)]
    ));
    assert_primitives_inside_discs(&painted);
}

fn assert_primitives_inside_discs(painted: &Paint) {
    for (&row, primitives) in &painted.primitives {
        let disc = painted.discs[&row];
        for primitive in primitives {
            let bounds = primitive.bounds();
            assert!(
                bounds.left() >= disc.left()
                    && bounds.top() >= disc.top()
                    && bounds.right() <= disc.right()
                    && bounds.bottom() <= disc.bottom(),
                "row {row}: primitive {bounds:?} escapes {disc:?}"
            );
        }
    }
}

#[gpui::test]
fn a_line_breakpoint_paints_as_it_did_before(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    owner.update(&mut visual, |view, cx| view.toggle_breakpoint_at(0, cx));
    let painted = paint(&mut visual);
    let [GlyphPrimitive::Quad(circle)] = &painted.primitives[&0][..] else {
        panic!("expected one unmarked circle");
    };
    assert_eq!(circle.bounds, painted.discs[&0]);
    assert_eq!(circle.corner_radii, (circle.bounds.size.width / 2.).into());
    owner.read_with(&visual, |_, cx| {
        let a = cx.global::<ThemeAdapter>();
        assert_eq!(
            circle.background,
            gpui::Background::from(crate::theme_adapter::color(
                a.theme.color.breakpoint_enabled
            ))
        );
        assert_eq!(circle.border_widths, length(a.scales.space.step_0).into());
        assert_eq!(circle.border_color, crate::theme_adapter::no_fill());
    });
}

#[gpui::test]
fn a_line_shift_from_typing_and_a_rename_update_the_list(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE.as_bytes());
    let root = temp.path().canonicalize().unwrap();
    let old = root.join("a.ts");
    let new = root.join("renamed.ts");
    let before_typing = owner.update(&mut visual, |view, cx| {
        view.open_project(root, cx);
        view.toggle_breakpoint_at(1, cx);
        assert_eq!(view.breakpoint_sources(), [(old.clone(), vec![2])]);
        view.breakpoint_revision()
    });
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    let before_rename = owner.read_with(&visual, |view, _| {
        assert_eq!(view.breakpoint_sources(), [(old.clone(), vec![3])]);
        view.breakpoint_revision()
    });
    assert_ne!(before_typing, before_rename);
    owner.update(&mut visual, |view, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            assert!(tree.request_context_path(&old, cx));
        });
    });
    visual.run_until_parked();
    visual.update(|window, app| {
        window.dispatch_action(Box::new(crate::actions::Rename), app);
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let input = view.line_input.as_mut().expect("rename input");
        input.buffer = tempest_text::Buffer::new("renamed.ts");
        input.selections = tempest_text::SelectionSet::caret(0);
        view.submit_tree_edit(false, cx);
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.breakpoint_sources(), [(new, vec![3])]);
        assert_ne!(view.breakpoint_revision(), before_rename);
    });
}

#[gpui::test]
fn the_kinds_scene_is_ready_and_paints_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE},
        state::{scenes::BreakpointScene, theme::Appearance},
    };
    for appearance in [Appearance::Dark, Appearance::Light] {
        let (temp, owner, mut visual) = setup(cx, b"");
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(root.join(KINDS_FILE), KINDS_SOURCE).unwrap();
        cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
        let kind = BreakpointScene::GutterKinds;
        for _ in 0..3 {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    if !view.breakpoint_scene_ready(kind) {
                        view.arrange_breakpoint_scene(kind, &root, window, cx);
                    }
                })
            });
            visual.run_until_parked();
            paint(&mut visual);
        }
        assert!(owner.read_with(&visual, |view, _| view.breakpoint_scene_ready(kind)));
        let painted = paint(&mut visual);
        for (group, kind) in [
            BreakpointKind::Line,
            BreakpointKind::Conditional,
            BreakpointKind::Logpoint,
        ]
        .into_iter()
        .enumerate()
        {
            for (row, look) in [
                BreakpointLook::Solid,
                BreakpointLook::Ring,
                BreakpointLook::Muted,
            ]
            .into_iter()
            .enumerate()
            {
                let row = group * 3 + row;
                assert_eq!(painted.kinds[&row], kind);
                assert_eq!(painted.breakpoints[&row], look);
                let primitives = &painted.primitives[&row];
                match kind {
                    BreakpointKind::Line => {
                        assert!(matches!(&primitives[..], [GlyphPrimitive::Quad(_)]))
                    }
                    BreakpointKind::Conditional => assert_eq!(primitives.len(), 3),
                    BreakpointKind::Logpoint => {
                        assert!(matches!(&primitives[..], [GlyphPrimitive::Path(_)]))
                    }
                }
            }
        }
        assert_eq!(painted.kinds.len(), 9);
        assert_primitives_inside_discs(&painted);
    }
}
