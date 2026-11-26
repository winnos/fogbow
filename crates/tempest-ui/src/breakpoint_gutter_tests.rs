use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

use gpui::{
    Bounds, Entity, EntityInputHandler, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point,
};

use crate::{
    foundation::Foundation,
    git_gutter_tests::{self, SOURCE},
    input::tests::{setup, state},
    state::{
        breakpoints::{BreakpointLook, LineBreakpoint},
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

#[derive(Default)]
struct Paint {
    rows: BTreeMap<usize, GutterRow>,
    breakpoints: BTreeMap<usize, BreakpointLook>,
    discs: BTreeMap<usize, Bounds<Pixels>>,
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

pub(crate) fn observe_breakpoint(row: usize, look: BreakpointLook, disc: Bounds<Pixels>) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.breakpoints.insert(row, look);
            paint.discs.insert(row, disc);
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

fn rows(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<LineBreakpoint> {
    owner.read_with(visual, |view, _| {
        view.documents.active().unwrap().breakpoints.rows().to_vec()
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 0,
            enabled: true
        }]
    );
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 0,
            enabled: false
        }]
    );
    assert_eq!(
        paint(&mut visual).breakpoints.get(&0),
        Some(&BreakpointLook::Muted)
    );
    click(&mut visual, at, MouseButton::Left, Modifiers::alt());
    assert!(rows(&owner, &visual)[0].enabled);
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 1,
            enabled: true
        }]
    );
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.dispatch_action(Box::new(crate::actions::ToggleBreakpointEnabled), cx)
    });
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 1,
            enabled: false
        }]
    );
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 1,
            enabled: true
        }]
    );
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
    assert_eq!(
        rows(&owner, &visual),
        [
            LineBreakpoint {
                row: 0,
                enabled: true
            },
            LineBreakpoint {
                row: 2,
                enabled: false
            },
        ]
    );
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 1,
            enabled: true
        }]
    );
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
    assert_eq!(
        rows(&owner, &visual),
        [LineBreakpoint {
            row: 1,
            enabled: true
        }]
    );
}
