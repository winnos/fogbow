use std::cell::RefCell;

use gpui::{
    Bounds, Entity, EntityInputHandler, Hsla, Modifiers, MouseMoveEvent, Pixels, TestAppContext,
    VisualTestContext, point,
};
use tempest_test::{BranchHits, Coverage, FileCoverage, LineHits, LineState, RunnerKind, Scope};

use crate::{
    foundation::Foundation,
    git_gutter_tests::{self, SOURCE},
    state::coverage::CoverageResult,
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
struct Paint {
    text_left: Option<Pixels>,
    marks: Vec<(usize, LineState, Bounds<Pixels>, Hsla)>,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_text_left(left: Pixels) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.text_left = Some(left);
        }
    });
}

pub(crate) fn observe_mark(row: usize, state: LineState, rect: Bounds<Pixels>, tint: Hsla) {
    PAINT.with(|paint| {
        if let Some(paint) = paint.borrow_mut().as_mut() {
            paint.marks.push((row, state, rect, tint));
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

fn add_coverage(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    owner.update(visual, |view, cx| {
        let path = view
            .documents
            .active()
            .unwrap()
            .key()
            .unwrap()
            .path()
            .to_owned();
        let result = CoverageResult::collect(
            path.parent().unwrap(),
            Coverage {
                complete: true,
                files: vec![FileCoverage {
                    path: path.clone(),
                    lines: [(1, 12), (2, 4), (3, 0)]
                        .map(|(line, hits)| LineHits { line, hits })
                        .to_vec(),
                    branches: vec![
                        BranchHits {
                            line: 2,
                            block: 0,
                            branch: 0,
                            hits: Some(4),
                        },
                        BranchHits {
                            line: 2,
                            block: 0,
                            branch: 1,
                            hits: Some(0),
                        },
                    ],
                }],
            },
        );
        view.tests
            .state
            .coverage
            .replace(result, RunnerKind::Jest, &Scope::All);
        view.sync_coverage_documents(cx);
        cx.notify();
    });
    visual.run_until_parked();
}

#[gpui::test]
fn covered_partial_and_uncovered_lines_paint_their_bars(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let painted = paint(&mut visual);
    visual.update(|_, cx| {
        let a = cx.global::<ThemeAdapter>();
        assert_eq!(
            painted
                .marks
                .iter()
                .map(|(row, state, rect, tint)| {
                    assert_eq!(rect.size.width, length(a.scales.metric.coverage_lane_width));
                    assert_eq!(rect.size.height, length(a.scales.typography.code_md.line));
                    assert_eq!(rect.right(), painted.text_left.unwrap());
                    (*row, *state, *tint)
                })
                .collect::<Vec<_>>(),
            [
                (0, LineState::Covered, color(a.theme.color.coverage_covered)),
                (1, LineState::Partial, color(a.theme.color.coverage_partial)),
                (
                    2,
                    LineState::Uncovered,
                    color(a.theme.color.coverage_uncovered)
                ),
            ]
        );
    });
    owner.update(&mut visual, |view, cx| {
        view.config_directory = Some(fixture.support.clone());
        view.open_bookmarks(&fixture.root);
        let id = view.documents.active().unwrap().id;
        view.update_line_bookmark(id, 0, None, cx);
    });
    visual.run_until_parked();
    let with_bookmark = paint(&mut visual);
    visual.update(|_, cx| {
        let width = length(
            cx.global::<ThemeAdapter>()
                .scales
                .metric
                .gutter_bookmark_lane,
        );
        assert_eq!(with_bookmark.marks, painted.marks);
        assert_eq!(
            with_bookmark.text_left.unwrap(),
            painted.text_left.unwrap() + width,
        );
    });
}

#[gpui::test]
fn a_document_without_coverage_keeps_its_text_origin(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    let uncovered = fixture.root.join("b.ts");
    std::fs::write(&uncovered, SOURCE).unwrap();
    owner.update(&mut visual, |view, cx| {
        view.open_document(uncovered.clone(), cx)
    });
    visual.run_until_parked();
    let before = paint(&mut visual).text_left.unwrap();
    owner.update(&mut visual, |view, cx| {
        view.open_document(fixture.root.join("a.ts"), cx)
    });
    visual.run_until_parked();
    add_coverage(&owner, &mut visual);
    assert!(paint(&mut visual).text_left.unwrap() > before);
    owner.update(&mut visual, |view, cx| view.open_document(uncovered, cx));
    visual.run_until_parked();
    let after = paint(&mut visual);
    assert_eq!(after.text_left, Some(before));
    assert!(after.marks.is_empty());
}

#[gpui::test]
fn clicking_a_mark_opens_the_hit_count_popover(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    for (row, label) in [
        "Covered · 12 hits",
        "Partial · 1 of 2 branches",
        "Not covered",
    ]
    .into_iter()
    .enumerate()
    {
        let bounds = paint(&mut visual).marks[row].2;
        git_gutter_tests::click(&mut visual, bounds.center());
        owner.read_with(&visual, |view, _| {
            let menu = view.menu.as_ref().unwrap();
            assert_eq!(menu.state.levels[0].rows[0].title(), label);
        });
        owner.update(&mut visual, |view, cx| {
            view.menu.as_mut().unwrap().animate = false;
            cx.notify();
        });
        visual.run_until_parked();
        let panel = visual.debug_bounds("menu-panel-0").unwrap();
        visual.update(|window, _| {
            assert_eq!(
                window.pixel_snap_point(panel.origin),
                window.pixel_snap_point(point(bounds.left(), bounds.bottom())),
            );
        });
        owner.update(&mut visual, |view, cx| view.clear_menu(cx));
    }
}

#[gpui::test]
fn escape_and_an_outside_click_dismiss_the_popover(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let at = paint(&mut visual).marks[0].2.center();
    git_gutter_tests::click(&mut visual, at);
    assert!(visual.debug_bounds("menu-panel-0").is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    visual.run_until_parked();
    assert!(owner.read_with(&visual, |view, _| view.menu.is_none()));

    git_gutter_tests::click(&mut visual, at);
    assert!(visual.debug_bounds("menu-panel-0").is_some());
    let bottom_right = owner.read_with(&visual, |view, _| {
        view.input.bounds.unwrap().1.bottom_right()
    });
    git_gutter_tests::click(&mut visual, bottom_right - point(length(2.), length(2.)));
    visual
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    visual.run_until_parked();
    assert!(owner.read_with(&visual, |view, _| view.menu.is_none()));
}

#[gpui::test]
fn editing_hides_the_marks_and_keeps_the_text_origin(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let before = paint(&mut visual);
    assert!(!before.marks.is_empty());
    visual.simulate_keystrokes("x");
    visual.run_until_parked();
    let edited = paint(&mut visual);
    assert!(owner.read_with(&visual, |view, _| view.documents.active().unwrap().dirty));
    assert!(edited.marks.is_empty());
    assert_eq!(edited.text_left, before.text_left);
}

#[gpui::test]
fn fold_chevrons_still_toggle_with_the_coverage_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let first = paint(&mut visual).marks[0].2;
    let at = point(first.left() - length(1.), first.center().y);
    visual.simulate_event(MouseMoveEvent {
        position: at,
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    visual.run_until_parked();
    git_gutter_tests::click(&mut visual, at);
    assert!(owner.read_with(&visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .folds
            .iter()
            .next()
            .is_some()
    }));
    git_gutter_tests::click(&mut visual, at);
    assert!(owner.read_with(&visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .folds
            .iter()
            .next()
            .is_none()
    }));
}

#[gpui::test]
fn the_change_lane_popup_still_opens_with_the_coverage_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        git_gutter_tests::setup(cx, &SOURCE.replace("f()", "old()"), SOURCE);
    let before = git_gutter_tests::marker_center(&mut visual, 0);
    add_coverage(&owner, &mut visual);
    let marker = git_gutter_tests::marker_center(&mut visual, 0);
    assert_eq!(marker, before);
    git_gutter_tests::click(&mut visual, marker);
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_some()));
}

#[gpui::test]
fn ime_bounds_and_click_x_match_the_text_origin_with_the_coverage_lane(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let text_left = paint(&mut visual).text_left.unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.select_at(0, false, false, cx);
            view.replace_and_mark_text_in_range(None, "tiếng", Some(5..5), window, cx);
        });
    });
    paint(&mut visual);
    visual.update(|window, app| {
        owner.read_with(app, |view, cx| {
            let (_, bounds) = view.input.bounds.unwrap();
            let ime = view.input_range_bounds(0..5, bounds, window, cx).unwrap();
            assert_eq!(ime.origin.x, text_left);
            assert_eq!(
                view.input_index_at(point(text_left, ime.center().y), window, cx),
                Some(0)
            );
            assert_eq!(
                view.input_index_at(point(ime.right(), ime.center().y), window, cx),
                Some(5)
            );
        });
    });
}

#[gpui::test]
fn undoing_the_edit_shows_the_marks_again(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = git_gutter_tests::setup(cx, SOURCE, SOURCE);
    add_coverage(&owner, &mut visual);
    let before = paint(&mut visual);
    assert_eq!(before.marks.len(), 3);
    visual.simulate_keystrokes("x");
    visual.run_until_parked();
    assert!(paint(&mut visual).marks.is_empty());
    visual.simulate_keystrokes("cmd-z");
    visual.run_until_parked();
    assert!(!owner.read_with(&visual, |view, _| view.documents.active().unwrap().dirty));
    // The first paint after the undo starts the disk-stamp check off the main thread.
    paint(&mut visual);
    visual.run_until_parked();
    let restored = paint(&mut visual);
    assert_eq!(
        restored
            .marks
            .iter()
            .map(|(row, state, _, _)| (*row, *state))
            .collect::<Vec<_>>(),
        before
            .marks
            .iter()
            .map(|(row, state, _, _)| (*row, *state))
            .collect::<Vec<_>>()
    );
    assert_eq!(restored.text_left, before.text_left);
}
