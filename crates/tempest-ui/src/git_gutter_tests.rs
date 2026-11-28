use std::{cell::RefCell, sync::Arc};

use gpui::{
    Bounds, Entity, EntityInputHandler, Modifiers, MouseButton, MouseMoveEvent, Pixels, Point,
    TestAppContext, VisualTestContext, point,
};
use tempest_git::discover;
use tempest_text::SelectionSet;

use crate::{
    foundation::Foundation,
    git::GitSession,
    git_test_support::{Fixture, WATCH_SETUP_TIMEOUT},
    input::tests::state,
    state::{
        diagnostics::{Diagnostic, Severity},
        git_markers::{ChangeKind, Marker},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, length},
};

#[derive(Default)]
struct Paint {
    changes: Vec<(usize, Marker, Bounds<Pixels>, Bounds<Pixels>)>,
    arrows: Vec<(usize, Bounds<Pixels>, Bounds<Pixels>)>,
    diagnostics: Vec<(usize, Bounds<Pixels>)>,
    numbers: Vec<(usize, Pixels)>,
    outlines: Vec<usize>,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_change(
    row: usize,
    marker: &Marker,
    bar: Bounds<Pixels>,
    lane: Bounds<Pixels>,
) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.changes.push((row, marker.clone(), bar, lane));
        }
    });
}

pub(crate) fn observe_chevron(row: usize, strip: Bounds<Pixels>, glyph: Bounds<Pixels>) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.arrows.push((row, strip, glyph));
        }
    });
}

pub(crate) fn observe_diagnostic(row: usize, bounds: Bounds<Pixels>) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.diagnostics.push((row, bounds));
        }
    });
}

pub(crate) fn observe_number(row: usize, right: Pixels) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.numbers.push((row, right));
        }
    });
}

pub(crate) fn observe_outline(row: usize) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.outlines.push(row);
        }
    });
}

pub(crate) fn outlined_rows(visual: &mut VisualTestContext) -> Vec<usize> {
    paint(visual).outlines
}

pub(crate) const SOURCE: &str = "function f() {\n  body();\n}\nbelow();\n";

pub(crate) fn setup(
    cx: &mut TestAppContext,
    head: &str,
    worktree: &str,
) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = Fixture::new();
    fixture.commit_file("a.ts", head);
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, worktree).unwrap();
    cx.executor().allow_parking();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let git_dir = discover(&fixture.root).unwrap().git_dir;
    let started = GitSession::start(fixture.open(), &git_dir, &fixture.support, false).unwrap();
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.install_git_session(started, cx);
        view.open_document(path, cx);
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    owner.read_with(cx, |view, _| {
        let session = view.git.session.as_ref().unwrap();
        session
            .watch_ready
            .recv_timeout(WATCH_SETUP_TIMEOUT)
            .unwrap();
        session.drain();
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    paint(&mut visual);
    (fixture, owner, visual)
}

fn paint(visual: &mut VisualTestContext) -> Paint {
    PAINT.with(|paint| paint.replace(Some(Paint::default())));
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    PAINT.with(|paint| paint.take().unwrap())
}

pub(crate) fn click(visual: &mut VisualTestContext, at: Point<Pixels>) {
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
}

pub(crate) fn marker_center(visual: &mut VisualTestContext, row: usize) -> Point<Pixels> {
    paint(visual)
        .changes
        .into_iter()
        .find(|(at, ..)| *at == row)
        .unwrap()
        .3
        .center()
}

fn enter_editor(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    let area = owner.read_with(visual, |view, _| view.input.bounds.unwrap().1);
    visual.simulate_event(MouseMoveEvent {
        position: area.origin + point(length(20.), length(20.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    visual.run_until_parked();
}

fn arrow(visual: &mut VisualTestContext, row: usize) -> Bounds<Pixels> {
    paint(visual)
        .arrows
        .into_iter()
        .find(|(at, ..)| *at == row)
        .unwrap()
        .1
}

fn folds(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<(usize, usize)> {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        doc.folds
            .iter()
            .map(|fold| {
                (
                    buffer.byte_to_line(fold.start),
                    buffer.byte_to_line(fold.end),
                )
            })
            .collect()
    })
}

fn select(owner: &Entity<Foundation>, visual: &mut VisualTestContext, byte: usize) {
    owner.update(visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().selections = SelectionSet::caret(byte);
        cx.notify();
    });
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        })
    });
}

#[gpui::test]
fn the_change_lane_is_reserved_only_inside_a_repository(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, SOURCE, SOURCE);
    let caret_x = |visual: &mut VisualTestContext| {
        visual.update(|window, app| {
            owner.read_with(app, |view, cx| {
                let (_, bounds) = view.input.bounds.unwrap();
                view.input_range_bounds(0..0, bounds, window, cx)
                    .unwrap()
                    .origin
                    .x
            })
        })
    };
    let with = caret_x(&mut visual);
    owner.update(&mut visual, |view, cx| {
        let adapter = cx.global::<ThemeAdapter>();
        let doc = view.documents.active().unwrap();
        assert_eq!(
            view.change_lane_width(doc, adapter),
            adapter.scales.metric.gutter_change_lane
        );
        view.git.state.repo = crate::state::git::Repo::Opening;
        assert_eq!(
            view.change_lane_width(doc, adapter),
            adapter.scales.metric.gutter_change_lane
        );
        view.git.marker_root = None;
    });
    let expected =
        visual.update(|_, cx| length(cx.global::<ThemeAdapter>().scales.metric.gutter_change_lane));
    assert_eq!(with - caret_x(&mut visual), expected);
}

#[gpui::test]
fn the_chevron_strip_rectangle_is_unchanged_by_the_change_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, SOURCE, SOURCE);
    enter_editor(&owner, &mut visual);
    let with = arrow(&mut visual, 0);
    let lane = owner.update(&mut visual, |view, cx| {
        let width = view.change_lane_width(
            view.documents.active().unwrap(),
            cx.global::<ThemeAdapter>(),
        );
        view.git.marker_root = None;
        length(width)
    });
    let without = arrow(&mut visual, 0);
    assert_eq!(with.size, without.size);
    assert_eq!(with.origin - point(lane, length(0.)), without.origin);
}

#[gpui::test]
fn a_marker_a_fold_chevron_and_a_diagnostic_dot_share_one_row(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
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
            message: "Problem".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    enter_editor(&owner, &mut visual);
    let geometry = paint(&mut visual);
    let (_, _, bar, lane) = &geometry.changes[0];
    let (_, fold, glyph) = geometry.arrows[0];
    let (diagnostic_row, dot) = geometry.diagnostics[0];
    assert_eq!(
        (geometry.changes[0].0, geometry.arrows[0].0, diagnostic_row),
        (0, 0, 0)
    );
    assert!(dot.right() < bar.origin.x && bar.right() < glyph.origin.x);
    select(&owner, &mut visual, SOURCE.find("below").unwrap());
    click(&mut visual, dot.center());
    assert_eq!(state(&owner, &visual).1.head, 0);
    assert!(folds(&owner, &visual).is_empty());
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
    click(&mut visual, fold.center());
    assert_eq!(folds(&owner, &visual), [(0, 2)]);
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
    click(&mut visual, lane.center());
    assert_eq!(folds(&owner, &visual), [(0, 2)]);
    assert!(owner.read_with(&visual, |view, _| {
        view.hunk_popup
            .as_ref()
            .map(|popup| &popup.press)
            .is_some_and(|press| press.row == 0)
    }));
}

#[gpui::test]
fn keyboard_and_gutter_folds_agree_with_the_change_lane(cx: &mut TestAppContext) {
    let text = "import a from 'a';\nimport b from 'b';\nconst obj = { x: {\n  field: 1\n},\n  z: 0\n}\nfunction g() {\n  body();\n}\n";
    let (_fixture, owner, mut visual) = setup(cx, &text.replace("field: 1", "field: 2"), text);
    enter_editor(&owner, &mut visual);
    let eligible: Vec<_> = paint(&mut visual)
        .arrows
        .iter()
        .map(|arrow| arrow.0)
        .collect();
    assert_eq!(eligible, [0, 2, 7]);
    for row in eligible {
        let at = arrow(&mut visual, row).center();
        click(&mut visual, at);
        let gutter = folds(&owner, &visual);
        assert_eq!(gutter.len(), 1);
        click(&mut visual, at);
        assert!(folds(&owner, &visual).is_empty());
        let byte = owner.read_with(&visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .line_to_byte(row)
        });
        select(&owner, &mut visual, byte);
        visual.simulate_keystrokes("alt-cmd-[");
        visual.run_until_parked();
        assert_eq!(folds(&owner, &visual), gutter);
        visual.simulate_keystrokes("alt-cmd-]");
        assert!(folds(&owner, &visual).is_empty());
    }
}

#[gpui::test]
fn fold_rehit_during_composition_with_the_change_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let head = SOURCE.find('\n').unwrap();
    select(&owner, &mut visual, head);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    assert_eq!(folds(&owner, &visual), [(0, 2)]);
    mark(&owner, &mut visual, "tiếng");
    let at = arrow(&mut visual, 0).center();
    assert_eq!(state(&owner, &visual).0, SOURCE);
    click(&mut visual, at);
    assert_eq!(
        state(&owner, &visual).0,
        format!("{}tiếng{}", &SOURCE[..head], &SOURCE[head..])
    );
    assert!(folds(&owner, &visual).is_empty());
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.input.drag.is_none());
    });
}

#[gpui::test]
fn fold_rehit_after_a_completion_newline_with_the_change_lane(cx: &mut TestAppContext) {
    let text = "prefix();\nfunction outer() {\n  if (ok) {\n    body();\n  }\n}\n";
    let (_fixture, owner, mut visual) = setup(cx, &text.replace("ok", "ready"), text);
    enter_editor(&owner, &mut visual);
    let at = arrow(&mut visual, 2).center();
    owner.update(&mut visual, |view, _| {
        crate::fold_tests::hold_newline_completion(view)
    });
    click(&mut visual, at);
    assert_eq!(state(&owner, &visual).0, format!("\n{text}"));
    assert_eq!(folds(&owner, &visual), [(2, 6)]);
    assert!(owner.read_with(&visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .completion
            .pending
            .is_none()
    }));
}

#[gpui::test]
fn the_full_row_strip_still_folds_with_the_change_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    enter_editor(&owner, &mut visual);
    let (_, strip, glyph) = paint(&mut visual).arrows[0];
    let top = point(strip.center().x, strip.origin.y + length(1.));
    let bottom = point(strip.center().x, strip.bottom() - length(1.));
    assert!(!glyph.contains(&top) && !glyph.contains(&bottom));
    click(&mut visual, top);
    assert_eq!(folds(&owner, &visual), [(0, 2)]);
    paint(&mut visual);
    click(&mut visual, bottom);
    assert!(folds(&owner, &visual).is_empty());
}

#[gpui::test]
fn horizontal_scroll_keeps_the_change_lane_fixed(cx: &mut TestAppContext) {
    let text = format!("const {} = {{\n  value: 1\n}}\n", "a".repeat(10_000));
    let (_fixture, owner, mut visual) =
        setup(cx, &text.replace(" = {", " = Object.freeze({"), &text);
    enter_editor(&owner, &mut visual);
    let before = paint(&mut visual);
    owner.update(&mut visual, |view, cx| view.scroll_editor(300., 0., cx));
    let after = paint(&mut visual);
    assert!(owner.read_with(
        &visual,
        |view, _| view.documents.active().unwrap().viewport.borrow().x >= 300.
    ));
    assert_eq!(before.changes[0].3, after.changes[0].3);
    assert_eq!(before.arrows[0].1, after.arrows[0].1);
}

#[gpui::test]
fn a_folded_header_shows_the_changes_it_hides(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("body", "old"), SOURCE);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    let geometry = paint(&mut visual);
    assert_eq!(geometry.changes.len(), 1);
    assert_eq!(geometry.changes[0].0, 0);
    assert_eq!(geometry.changes[0].1.rows, 1..2);
    click(&mut visual, geometry.changes[0].3.center());
    owner.read_with(&visual, |view, _| {
        let press = view.hunk_popup.as_ref().map(|popup| &popup.press).unwrap();
        assert_eq!(press.represented_rows, 0..3);
        assert_eq!(press.document, view.documents.active.unwrap());
        assert_eq!(press.marker.rows, 1..2);
        assert_eq!(press.anchor, geometry.changes[0].3);
    });
}

#[gpui::test]
fn line_numbers_end_before_the_change_lane(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) = setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let geometry = paint(&mut visual);
    let (_, _, bar, lane) = geometry.changes[0];
    assert_eq!(geometry.numbers[0].1, lane.origin.x);
    assert!(geometry.numbers[0].1 < bar.origin.x);
}

#[gpui::test]
fn a_press_on_a_marker_neither_folds_nor_moves_the_caret(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let head = SOURCE.find("below").unwrap();
    select(&owner, &mut visual, head);
    enter_editor(&owner, &mut visual);
    let (_, _, _, lane) = paint(&mut visual).changes[0];
    click(
        &mut visual,
        point(lane.origin.x - length(1.), lane.center().y),
    );
    assert_eq!(state(&owner, &visual).1.head, head);
    assert!(folds(&owner, &visual).is_empty());
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_some()));
}

#[gpui::test]
fn a_deleted_run_paints_between_two_rows(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) = setup(cx, "keep\ndelete\nlast\n", "keep\nlast\n");
    let geometry = paint(&mut visual);
    let (row, marker, bar, lane) = &geometry.changes[0];
    assert_eq!((*row, marker.kind), (1, ChangeKind::Deleted));
    assert_eq!(bar.center().y, lane.origin.y);
    assert_eq!(bar.size.width, lane.size.width);
}

#[gpui::test]
fn telex_marked_text_on_a_changed_row_keeps_its_marker_and_row(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("body", "old"), SOURCE);
    let head = SOURCE.find("body").unwrap();
    select(&owner, &mut visual, head);
    let before = paint(&mut visual).changes[0].clone();
    for text in ["tiế", "tiếng"] {
        mark(&owner, &mut visual, text);
        assert_eq!(paint(&mut visual).changes[0], before);
        assert_eq!(state(&owner, &visual).0, SOURCE);
    }
    visual.update(|window, app| owner.update(app, |view, cx| view.unmark_text(window, cx)));
    assert_eq!(
        state(&owner, &visual).0,
        format!("{}tiếng{}", &SOURCE[..head], &SOURCE[head..])
    );
    assert_eq!(paint(&mut visual).changes[0], before);
}

#[gpui::test]
fn a_folded_header_paints_hidden_changes_and_diagnostics_beside_its_chevron(
    cx: &mut TestAppContext,
) {
    let (_fixture, owner, mut visual) = setup(cx, &SOURCE.replace("body", "old"), SOURCE);
    let body = SOURCE.find("body").unwrap();
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = Arc::new(vec![Diagnostic {
            server: tempest_lsp::lifecycle::ServerId(1),
            range: body..body + 4,
            severity: Severity::Warning,
            unnecessary: false,
            deprecated: false,
            source: None,
            code: None,
            message: "Hidden problem".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    enter_editor(&owner, &mut visual);
    let open = paint(&mut visual);
    assert_eq!(
        (open.changes[0].0, open.diagnostics[0].0, open.arrows[0].0),
        (1, 1, 0)
    );
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    assert_eq!(folds(&owner, &visual), [(0, 2)]);
    let folded = paint(&mut visual);
    assert_eq!(
        folded
            .changes
            .iter()
            .map(|(row, marker, ..)| (*row, marker.rows.clone()))
            .collect::<Vec<_>>(),
        [(0, 1..2)]
    );
    assert_eq!(
        folded
            .diagnostics
            .iter()
            .map(|(row, _)| *row)
            .collect::<Vec<_>>(),
        [0]
    );
    let (_, _, bar, lane) = folded.changes[0].clone();
    let (_, fold, glyph) = folded.arrows[0];
    let (_, dot) = folded.diagnostics[0];
    assert!(dot.right() < bar.origin.x && bar.right() < glyph.origin.x);
    assert!(lane.right() <= fold.origin.x);
    assert_eq!(bar.center().y.round(), glyph.center().y.round());
    click(&mut visual, fold.center());
    assert!(folds(&owner, &visual).is_empty());
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
}
