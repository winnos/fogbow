use crate::{
    foundation::Foundation,
    input::tests::setup,
    state::{
        editor_groups::GroupId,
        folds::Fold,
        theme::Color,
        wrap::{Affinity, Navigation, move_row_edge},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    Bounds, Entity, EntityInputHandler, Pixels, Quad, TestAppContext, VisualTestContext, size,
};
use std::{cell::RefCell, ops::Range, sync::Arc};
use tempest_text::SelectionSet;

#[path = "lens_rows_tests.rs"]
mod lens_rows_tests;

pub(crate) struct PaintedRow {
    pub index: usize,
    pub display: usize,
    pub continuation: bool,
    pub bytes: Range<usize>,
    pub right: f32,
    pub placeholder: bool,
}

#[derive(Default)]
struct Paint {
    panes: Vec<(GroupId, Vec<PaintedRow>)>,
    numbers: Vec<(GroupId, usize, usize)>,
    lanes: Vec<PaintedLanes>,
}

struct PaintedLanes {
    index: usize,
    display: usize,
    numbers: Bounds<Pixels>,
    run: Bounds<Pixels>,
    fold: Bounds<Pixels>,
    breakpoint: bool,
    chevron: bool,
}

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

pub(crate) fn observe_rows(pane: GroupId, rows: impl FnOnce() -> Vec<PaintedRow>) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(paint) = paint {
            paint.panes.push((pane, rows()));
        }
    });
}

pub(crate) fn observe_number(pane: GroupId, index: usize, display: usize) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(paint) = paint {
            paint.numbers.push((pane, index, display));
        }
    });
}

pub(crate) fn observe_lanes(
    index: usize,
    display: usize,
    numbers: Bounds<Pixels>,
    run: Bounds<Pixels>,
    fold: Bounds<Pixels>,
    breakpoint: bool,
    chevron: bool,
) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(paint) = paint {
            paint.lanes.push(PaintedLanes {
                index,
                display,
                numbers,
                run,
                fold,
                breakpoint,
                chevron,
            });
        }
    });
}

fn paint(visual: &mut VisualTestContext) -> Paint {
    PAINT.replace(Some(Paint::default()));
    draw(visual);
    PAINT.take().unwrap()
}

fn quads(
    visual: &mut VisualTestContext,
    token: impl FnOnce(&crate::state::theme::Colors) -> Color,
) -> Vec<Quad> {
    visual.update(|window, cx| {
        let ink = color(token(&cx.global::<ThemeAdapter>().theme.color)).into();
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == ink)
            .collect()
    })
}

fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn set_wrap(owner: &Entity<Foundation>, visual: &mut VisualTestContext, on: bool) {
    owner.update(visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.views.extras.wrap.override_on = Some(on);
        cx.notify();
    });
}

fn setup_wrap(
    cx: &mut TestAppContext,
    text: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut visual) = setup(cx, text.as_bytes());
    visual.simulate_resize(size(length(720.), length(460.)));
    set_wrap(&owner, &mut visual, true);
    draw(&mut visual);
    (temp, owner, visual)
}

#[gpui::test]
fn there_is_no_horizontal_scroll_while_wrapped(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(100));
    owner.update(&mut visual, |view, cx| view.scroll_editor(100., 0., cx));
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        let v = view.documents.active().unwrap().viewport.borrow();
        assert_eq!(v.x, 0.);
        assert_eq!(v.content_width, v.width);
    });
}

#[gpui::test]
fn the_last_wrapped_row_of_a_file_scrolls_into_view(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(700));
    owner.update(&mut visual, |view, cx| view.scroll_editor(0., f32::MAX, cx));
    let painted = paint(&mut visual);
    owner.read_with(&visual, |view, cx| {
        let v = view.documents.active().unwrap().viewport.borrow();
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        assert!(v.y > 0.);
        assert_eq!(v.y + v.height, v.content_height);
        assert_eq!(v.visible.end, (v.content_height / line) as usize);
        let last = painted.panes[0].1.last().unwrap();
        assert_eq!(last.display + 1, v.visible.end);
        assert_eq!(
            last.bytes.end,
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .len_bytes()
        );
    });
}

#[gpui::test]
fn a_long_line_paints_as_several_rows_with_one_number(cx: &mut TestAppContext) {
    let (_temp, _owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let painted = paint(&mut visual);
    let (pane, rows) = &painted.panes[0];
    assert!(rows.len() >= 3);
    assert!(rows.iter().all(|row| row.index == 0));
    assert!(!rows[0].continuation);
    assert!(rows[1..].iter().all(|row| row.continuation));
    assert_eq!(painted.numbers, [(*pane, 0, 0)]);
    assert!(
        rows.windows(2)
            .all(|rows| rows[0].bytes.end == rows[1].bytes.start)
    );
}

#[gpui::test]
fn wrapped_rows_break_at_the_text_width(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(
        cx,
        &format!("    {}", "abcdefghijkl界 e\u{301}\t".repeat(25)),
    );
    let painted = paint(&mut visual);
    owner.read_with(&visual, |view, _| {
        let width = view.documents.active().unwrap().viewport.borrow().width;
        let rows = &painted.panes[0].1;
        assert!(rows.len() > 1);
        assert!(rows.iter().all(|row| row.right <= width));
        assert!(rows.iter().any(|row| row.right > width / 2.));
    });
}

fn fold_header(owner: &Entity<Foundation>, visual: &mut VisualTestContext, last: usize) {
    owner.update(visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: buffer.line_to_byte(1) - 1,
                end: buffer.line_to_byte(last + 1) - 1,
                closer: None,
            }
        ));
        cx.notify();
    });
}

#[gpui::test]
fn a_folded_header_wraps_and_keeps_its_placeholder_on_the_last_row(cx: &mut TestAppContext) {
    let text = format!("{}\nhidden\nafter", "header ".repeat(30));
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    fold_header(&owner, &mut visual, 1);
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let header = rows.split(|row| row.index != 0).next().unwrap();
    assert!(header.len() > 1);
    assert!(header.last().unwrap().placeholder);
    assert!(
        header[..header.len() - 1]
            .iter()
            .all(|row| !row.placeholder)
    );
    assert_eq!(rows[header.len()].index, 2);
}

#[gpui::test]
fn hidden_rows_add_no_wrapped_rows(cx: &mut TestAppContext) {
    let header = "header ".repeat(30);
    let text = format!("{header}\n{}\nafter", "hidden ".repeat(500));
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let before = owner.read_with(&visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .wrap
            .as_ref()
            .unwrap()
            .first_display(1)
    });
    fold_header(&owner, &mut visual, 1);
    draw(&mut visual);
    owner.read_with(&visual, |view, cx| {
        let v = view.documents.active().unwrap().viewport.borrow();
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        assert_eq!(v.wrap.as_ref().unwrap().display_rows(), before + 1);
        assert_eq!(v.content_height, (before + 1) as f32 * line);
    });
}

fn scaled_geometry(owner: &Entity<Foundation>, visual: &mut VisualTestContext) -> (f32, f32, f32) {
    visual.update(|window, cx| {
        let view = owner.read(cx);
        let v = view.documents.active().unwrap().viewport.borrow();
        let (_, bounds) = view.input.bounds.unwrap();
        let s = &cx.global::<ThemeAdapter>().scales;
        let scale = window.scale_factor();
        (
            f32::from(bounds.right()) * scale,
            (f32::from(bounds.top()) + s.space.step_1 - v.y) * scale,
            s.typography.code_md.line * scale,
        )
    })
}

#[gpui::test]
fn a_selection_across_a_break_fills_the_first_row_to_the_edge(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let end = paint(&mut visual).panes[0].1[0].bytes.end;
    owner.update(&mut visual, |view, cx| {
        view.select_at(end - 1, false, false, cx);
        view.select_at(end + 2, true, false, cx);
    });
    draw(&mut visual);
    let (right, y, line) = scaled_geometry(&owner, &mut visual);
    let quads = quads(&mut visual, |c| c.editor_selection);
    let first = quads
        .iter()
        .find(|quad| (quad.bounds.origin.y.as_f32() - y).abs() < 0.1)
        .unwrap();
    assert!((first.bounds.right().as_f32() - right).abs() < 0.1);
    assert!(
        quads
            .iter()
            .any(|quad| (quad.bounds.origin.y.as_f32() - y - line).abs() < 0.1)
    );
}

#[gpui::test]
fn find_and_usage_marks_paint_on_the_row_that_holds_them(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(40));
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| view.open_find(window, cx));
        window.replace_root(cx, |_, _| {
            crate::editor::display_tests::EditorOnly(owner.clone())
        });
    });
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let within = |i: usize| rows[i].bytes.start + 2..rows[i].bytes.start + 5;
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.find.ranges = Arc::new(vec![within(1)]);
        doc.usages
            .replace(vec![(within(2), tempest_lsp::highlight::Kind::Read)]);
        doc.usages.version = doc.version;
        cx.notify();
    });
    draw(&mut visual);
    let (_, y, line) = scaled_geometry(&owner, &mut visual);
    for (quads, row) in [
        (quads(&mut visual, |c| c.editor_find_match), 1.),
        (quads(&mut visual, |c| c.editor_usage_read), 2.),
    ] {
        assert_eq!(quads.len(), 1, "marks on display row {row}");
        assert!((quads[0].bounds.origin.y.as_f32() - y - row * line).abs() < 0.1);
        assert!(quads[0].bounds.size.width.as_f32() > 0.);
    }
}

#[gpui::test]
fn the_current_line_highlight_sits_on_the_carets_display_row(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(40));
    let painted = paint(&mut visual);
    let row = &painted.panes[0].1[2];
    owner.update(&mut visual, |view, cx| {
        view.select_at(row.bytes.start + 2, false, false, cx)
    });
    draw(&mut visual);
    let (_, y, line) = scaled_geometry(&owner, &mut visual);
    let highlights = quads(&mut visual, |c| c.editor_current_line);
    assert_eq!(highlights.len(), 1);
    assert!((highlights[0].bounds.origin.y.as_f32() - y - row.display as f32 * line).abs() < 0.1);
}

#[gpui::test]
fn the_caret_paints_on_the_row_of_its_affinity(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(40));
    let boundary = paint(&mut visual).panes[0].1[0].bytes.end;
    owner.update(&mut visual, |view, cx| {
        view.select_at(boundary, false, false, cx);
        view.hold_scene_caret(cx);
    });
    for display in [1., 0.] {
        draw(&mut visual);
        let (_, y, line) = scaled_geometry(&owner, &mut visual);
        let carets: Vec<_> = quads(&mut visual, |c| c.editor_caret)
            .into_iter()
            .filter(|quad| {
                quad.bounds.origin.y.as_f32() >= y - 0.1
                    && (quad.bounds.size.height.as_f32() - line).abs() < 0.1
            })
            .collect();
        assert_eq!(carets.len(), 1);
        assert!((carets[0].bounds.origin.y.as_f32() - y - display * line).abs() < 0.1);
        if display == 1. {
            owner.update(&mut visual, |view, cx| {
                let doc = view.documents.active().unwrap();
                let map = doc.viewport.borrow();
                let nav = move_row_edge(
                    map.wrap.as_ref().unwrap(),
                    doc.buffer.as_ref().unwrap(),
                    &Navigation::new(SelectionSet::caret(0)),
                    true,
                    false,
                );
                assert_eq!(nav.selections(), &doc.selections);
                assert_eq!(nav.affinity(0), Affinity::Upstream);
                view.input.wrap_navigation = Some((doc.id, doc.views.live, doc.version, nav));
                cx.notify();
            });
        }
    }
}

#[gpui::test]
fn indent_guides_run_through_continuation_rows(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &format!("    {}", "abcdefghij ".repeat(40)));
    let (_, y, line) = scaled_geometry(&owner, &mut visual);
    let quads = quads(&mut visual, |c| c.editor_indent_guide_active);
    let first = quads
        .iter()
        .find(|quad| (quad.bounds.origin.y.as_f32() - y).abs() < 0.1)
        .unwrap();
    assert!(quads.iter().any(|quad| {
        quad.bounds.origin.x == first.bounds.origin.x
            && (quad.bounds.origin.y.as_f32() - y - line).abs() < 0.1
    }));
}

#[gpui::test]
fn a_very_long_line_shapes_only_visible_slices(cx: &mut TestAppContext) {
    let text = "x".repeat(120_000);
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    owner.update(&mut visual, |view, cx| view.scroll_editor(0., 400., cx));
    crate::editor::take_shaped_text_bytes();
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    assert!(rows[0].continuation);
    let visible: usize = rows.iter().map(|row| row.bytes.len()).sum();
    let shaped = crate::editor::take_shaped_text_bytes();
    assert!(
        shaped >= visible && shaped <= visible + rows.len() + 16,
        "{shaped} for {visible} visible bytes"
    );
    owner.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .segments
                .is_empty()
        );
    });
}

#[gpui::test]
fn an_unwrapped_view_lays_out_exactly_as_before(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, "abc\n\txyz\n");
    set_wrap(&owner, &mut visual, false);
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .enumerate()
            .all(|(index, row)| row.index == index && row.display == index && !row.continuation)
    );
    assert_eq!(
        rows.iter().map(|row| row.bytes.clone()).collect::<Vec<_>>(),
        [0..4, 4..9, 9..9]
    );
    owner.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .wrap
                .is_none()
        );
    });
}

#[gpui::test]
fn each_split_pane_wraps_at_its_own_width(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(26));
    visual.simulate_resize(size(length(1250.), length(560.)));
    visual.dispatch_action(crate::actions::SplitRight);
    owner.update(&mut visual, |view, cx| {
        view.documents.groups.set_ratio(&[], 0, 0.34);
        cx.notify();
    });
    let painted = paint(&mut visual);
    owner.read_with(&visual, |view, _| {
        let order = view.documents.groups.order();
        let doc = view.documents.active().unwrap();
        let left = doc.view_of(order[0]).viewport.borrow();
        let right = doc.view_of(order[1]).viewport.borrow();
        assert!(left.width < right.width);
        assert!(
            left.wrap.as_ref().unwrap().display_rows()
                > right.wrap.as_ref().unwrap().display_rows()
        );
        assert_eq!(painted.panes.len(), 2);
        for (id, rows) in &painted.panes {
            let v = doc.view_of(*id).viewport.borrow();
            assert_eq!(rows.len(), v.wrap.as_ref().unwrap().display_rows());
        }
    });
}

#[gpui::test]
fn ime_bounds_after_enter_on_a_wrapped_line_before_any_paint(cx: &mut TestAppContext) {
    let text = "abcdefghij ".repeat(40);
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let painted = paint(&mut visual);
    let position = painted.panes[0].1[2].bytes.start + 4;
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.select_at(position, false, false, cx);
            let (_, editor) = view.input.bounds.unwrap();
            view.replace_text_in_range(None, "\n", window, cx);
            let doc = view.documents.active().unwrap();
            let key = doc.viewport.borrow().wrap.as_ref().unwrap().key();
            assert_eq!(key.version, doc.version);
            assert!(!doc.viewport.borrow().wrap.as_ref().unwrap().matches(&key));
            let head = doc.selections.selections[0].head;
            let bounds = view
                .bounds_for_range(head..head, editor, window, cx)
                .unwrap();
            let doc = view.documents.active().unwrap();
            let v = doc.viewport.borrow();
            let wrap = v.wrap.as_ref().unwrap();
            assert!(wrap.matches(&key));
            let row = wrap.locate(doc.buffer.as_ref().unwrap(), head, Affinity::Downstream);
            assert_eq!(row.line, 1);
            assert!(row.display > 1);
            let s = &cx.global::<ThemeAdapter>().scales;
            assert_eq!(
                bounds.top(),
                editor.top()
                    + length(s.space.step_1 + row.display as f32 * s.typography.code_md.line - v.y)
            );
        });
    });
}

#[gpui::test]
fn the_committed_wrap_map_survives_a_composition(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, "committed");
    let committed = owner.read_with(&visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .wrap
            .as_ref()
            .unwrap()
            .clone()
    });
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let (_, editor) = view.input.bounds.unwrap();
            let mark = "telex ".repeat(25);
            view.replace_and_mark_text_in_range(None, &mark, None, window, cx);
            let bounds = view
                .bounds_for_range(mark.len()..mark.len(), editor, window, cx)
                .unwrap();
            assert!(
                bounds.top()
                    > editor.top()
                        + length(cx.global::<ThemeAdapter>().scales.typography.code_md.line)
            );
        });
    });
    let painted = paint(&mut visual);
    assert!(painted.panes[0].1.len() > 1);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        assert_eq!(map.display_rows(), 1);
        assert!(map.matches(&committed.key()));
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "committed");
    });
}

#[gpui::test]
fn the_gutter_lanes_align_with_the_first_row(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let path = temp.path().join(crate::test_scenes::GUTTER_FILE);
    let text = format!(
        "describe('{}', () => {{\n    test('case', () => {{}});\n}});\n",
        "checkout ".repeat(26),
    );
    std::fs::write(&path, &text).unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let path = doc.key().unwrap().path().to_path_buf();
        view.tests.state.expect_listing(&path, doc.version);
        assert!(view.tests.state.set_listed(
            &path,
            doc.version,
            tempest_test::list_tests_for(tempest_test::RunnerKind::Vitest, &path, &text),
        ));
        view.toggle_breakpoint_at(0, cx);
    });
    fold_header(&owner, &mut visual, 2);
    let plain = paint(&mut visual);
    let original = plain.lanes.iter().find(|lane| lane.index == 0).unwrap();
    assert!(original.breakpoint && original.chevron);
    set_wrap(&owner, &mut visual, true);
    let wrapped = paint(&mut visual);
    let painted: Vec<_> = wrapped
        .lanes
        .iter()
        .filter(|lane| lane.index == 0)
        .collect();
    assert!(wrapped.panes[0].1[1].continuation);
    assert_eq!(painted.len(), 1);
    let first = painted[0];
    assert_eq!(first.display, 0);
    assert!(first.breakpoint && first.chevron);
    for (before, after) in [
        (original.numbers, first.numbers),
        (original.run, first.run),
        (original.fold, first.fold),
    ] {
        assert_eq!(before, after);
    }
    let run = crate::run_lane_tests::paint(&mut visual);
    assert!(first.run.contains(&run.icons[&0].2.center()));
}

#[gpui::test]
fn the_change_bar_covers_every_row_of_a_changed_line(cx: &mut TestAppContext) {
    use crate::state::git_markers::{ChangeKind, Marker};

    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    visual.update(|window, cx| {
        window.replace_root(cx, |_, _| {
            crate::editor::display_tests::EditorOnly(owner.clone())
        });
    });
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        view.git.marker_root = doc.path.parent().map(std::path::Path::to_path_buf);
        assert!(doc.changes.publish(
            doc.changes.generation,
            vec![Marker {
                rows: 0..1,
                kind: ChangeKind::Modified,
                staged: false,
            }]
        ));
        cx.notify();
    });
    let painted = paint(&mut visual);
    let (_, y, line) = scaled_geometry(&owner, &mut visual);
    let mut bars = quads(&mut visual, |c| c.git_modified);
    bars.sort_by(|left, right| {
        left.bounds
            .origin
            .y
            .as_f32()
            .total_cmp(&right.bounds.origin.y.as_f32())
    });
    assert_eq!(bars.len(), painted.panes[0].1.len());
    assert!(bars.len() > 1);
    let delta = bars[0].bounds.origin.y.as_f32() - y;
    for (bar, row) in bars.iter().zip(&painted.panes[0].1) {
        assert_eq!(bar.bounds.origin.x, bars[0].bounds.origin.x);
        let expected_y = y + delta + row.display as f32 * line;
        assert!(
            (bar.bounds.origin.y.as_f32() - expected_y).abs() < 0.1,
            "{bar:?} at display row {} (expected y {expected_y})",
            row.display
        );
    }
}

#[gpui::test]
fn scrollbar_diagnostics_follow_the_wrapped_projection(cx: &mut TestAppContext) {
    use crate::state::diagnostics::{Diagnostic, Severity};

    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(100));
    let painted = paint(&mut visual);
    let row = &painted.panes[0].1[3];
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = Arc::new(vec![Diagnostic::local(
            tempest_lsp::lifecycle::ServerId(0),
            row.bytes.start + 1..row.bytes.start + 2,
            Severity::Warning,
            "wrap fixture",
            None,
            "diagnostic on a continuation".into(),
        )]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    draw(&mut visual);
    let (mark_count, mark_y, mark_width) = visual.update(|window, cx| {
        let view = owner.read(cx);
        let v = view.documents.active().unwrap().viewport.borrow();
        let (_, editor) = view.input.bounds.unwrap();
        let s = &cx.global::<ThemeAdapter>().scales;
        let height = v.height - s.metric.scrollbar_inset * 2.;
        let projected =
            (row.display as f32 / v.wrap.as_ref().unwrap().display_rows() as f32 * height).floor();
        let scale = window.scale_factor();
        let count = view.problems.borrow().marks_computations;
        (
            count,
            (f32::from(editor.top()) + s.space.step_1 + s.metric.scrollbar_inset + projected)
                * scale,
            s.metric.scrollbar_mark_width * scale,
        )
    });
    let marks = quads(&mut visual, |c| c.diag_warning);
    assert!(marks.iter().any(|mark| {
        (mark.bounds.origin.y.as_f32() - mark_y).abs() < 0.1
            && (mark.bounds.size.width.as_f32() - mark_width).abs() < 0.1
    }));
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.problems.borrow().marks_computations, mark_count);
    });
}

#[gpui::test]
fn resizing_keeps_the_top_text_in_place(cx: &mut TestAppContext) {
    let text = format!(
        "{}\ntop anchor\n{}",
        "abcdefghij ".repeat(160),
        "tail\n".repeat(80)
    );
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let expected_byte = text.find("top anchor").unwrap();
    let (line, before_display) = owner.read_with(&visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let v = doc.viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        (
            line,
            map.locate(buffer, expected_byte, Affinity::Downstream)
                .display,
        )
    });
    let remainder = -3.;
    owner.update(&mut visual, |view, cx| {
        view.scroll_editor(0., before_display as f32 * line + remainder, cx);
    });
    draw(&mut visual);
    visual.simulate_resize(size(length(1100.), length(460.)));
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.viewport.borrow();
        let buffer = doc.buffer.as_ref().unwrap();
        let map = v.wrap.as_ref().unwrap();
        let after_display = map
            .locate(buffer, expected_byte, Affinity::Downstream)
            .display;
        assert!(after_display < before_display);
        let top = map.row_at(buffer, (v.y / line).ceil() as usize);
        assert_eq!(top.bytes.start, expected_byte);
        assert_eq!(v.y - top.display as f32 * line, remainder);
        assert_eq!(v.top_text, Some((expected_byte, remainder)));
    });
}

#[gpui::test]
fn a_sibling_edit_keeps_the_parked_panes_top_wrap_slice(cx: &mut TestAppContext) {
    let text = format!(
        "before\n{}\n{}",
        "abcdefghij ".repeat(160),
        "tail\n".repeat(80)
    );
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    visual.simulate_resize(size(length(1250.), length(530.)));
    visual.dispatch_action(crate::actions::SplitRight);
    draw(&mut visual);
    let (left, line) = owner.read_with(&visual, |view, cx| {
        let order = view.documents.groups.order();
        assert_eq!(view.documents.groups.focused(), order[1]);
        (
            order[0],
            cx.global::<ThemeAdapter>().scales.typography.code_md.line,
        )
    });
    let display = 12;
    let remainder = -4.;
    let insertion = format!("{}\n", "inserted ".repeat(75));
    let expected_byte = owner.update(&mut visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let mut v = doc.view_of(left).viewport.borrow_mut();
        let row = v
            .wrap
            .as_ref()
            .unwrap()
            .row_at(doc.buffer.as_ref().unwrap(), display);
        assert!(!row.first);
        v.scroll_to(0., display as f32 * line + remainder);
        cx.notify();
        row.bytes.start
    });
    draw(&mut visual);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.select_at(0, false, false, cx);
            view.replace_text_in_range(None, &insertion, window, cx);
            let doc = view.documents.active().unwrap();
            let v = doc.view_of(left).viewport.borrow();
            let map = v.wrap.as_ref().unwrap();
            assert_eq!(map.key().version, doc.version);
            assert!(!map.matches(&map.key()));
        });
    });
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.view_of(left).viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        let top = map.row_at(doc.buffer.as_ref().unwrap(), (v.y / line).ceil() as usize);
        let inserted_rows = map.first_display(1);
        assert!(inserted_rows > 1);
        assert_eq!(top.display, display + inserted_rows);
        assert_eq!(top.bytes.start, expected_byte + insertion.len());
        assert_eq!(v.y - top.display as f32 * line, remainder);
        assert!(!v.restore_top);
    });
}

fn primary(owner: &Entity<Foundation>, visual: &VisualTestContext) -> tempest_text::Selection {
    owner.read_with(visual, |view, _| {
        view.documents.active().unwrap().selections.selections[0]
    })
}

fn select(owner: &Entity<Foundation>, visual: &mut VisualTestContext, byte: usize) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(byte, false, false, cx);
        });
    });
}

#[gpui::test]
fn down_in_wrapped_cjk_text_keeps_the_x_goal(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(
        cx,
        &format!("{}\nx\n{}", "𠀀".repeat(160), "0123456789".repeat(18),),
    );
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let wide = rows.iter().rev().find(|row| row.index == 0).unwrap();
    assert!(wide.continuation && wide.bytes.len() >= "𠀀𠀀𠀀".len());
    let short = rows.iter().find(|row| row.index == 1).unwrap();
    let ascii = rows.iter().find(|row| row.index == 2).unwrap();
    let byte = wide.bytes.start + "𠀀𠀀𠀀".len();
    select(&owner, &mut visual, byte);
    visual.simulate_keystrokes("down");
    assert_eq!(primary(&owner, &visual).head, short.bytes.start + 1);
    visual.simulate_keystrokes("down");
    let next = primary(&owner, &visual).head - ascii.bytes.start;
    assert!(next >= 5, "three wide glyphs landed at ASCII column {next}");
    visual.simulate_keystrokes("up up");
    assert_eq!(primary(&owner, &visual).head, byte);
}

#[gpui::test]
fn up_and_down_follow_display_rows(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let start = rows[0].bytes.start + 4;
    select(&owner, &mut visual, start);
    visual.simulate_keystrokes("down");
    assert_eq!(primary(&owner, &visual).head, rows[1].bytes.start + 4);
    visual.simulate_keystrokes("up");
    assert_eq!(primary(&owner, &visual).head, start);
}

#[gpui::test]
fn cmd_left_and_right_go_to_the_display_row_edges(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let painted = paint(&mut visual);
    let row = &painted.panes[0].1[1];
    let head = row.bytes.start + 4;
    select(&owner, &mut visual, head);
    visual.simulate_keystrokes("cmd-right");
    assert_eq!(primary(&owner, &visual).head, row.bytes.end);
    visual.simulate_keystrokes("cmd-left");
    assert_eq!(primary(&owner, &visual).head, row.bytes.start);
    select(&owner, &mut visual, head);
    visual.simulate_keystrokes("shift-cmd-right");
    assert_eq!(primary(&owner, &visual).range(), head..row.bytes.end);
    visual.simulate_keystrokes("shift-cmd-left");
    assert_eq!(primary(&owner, &visual).range(), row.bytes.start..head);
}

#[gpui::test]
fn home_and_end_go_to_the_display_row_edges(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let painted = paint(&mut visual);
    let row = &painted.panes[0].1[1];
    select(&owner, &mut visual, row.bytes.start + 4);
    visual.simulate_keystrokes("end");
    assert_eq!(primary(&owner, &visual).head, row.bytes.end);
    visual.simulate_keystrokes("home");
    assert_eq!(primary(&owner, &visual).head, row.bytes.start);
}

#[gpui::test]
fn cmd_right_then_typing_stays_on_the_same_row_until_it_overflows(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let end = paint(&mut visual).panes[0].1[0].bytes.end;
    visual.simulate_keystrokes("cmd-right");
    let y = character_bounds(&owner, &mut visual, end..end).top();
    let next = character_bounds(&owner, &mut visual, end + 1..end + 1).top();
    assert!(y < next);
    visual.simulate_input("Z");
    assert_eq!(primary(&owner, &visual).head, end + 1);
    assert_eq!(
        character_bounds(&owner, &mut visual, end + 1..end + 1).top(),
        next
    );
}

fn character_bounds(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    range: Range<usize>,
) -> Bounds<Pixels> {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.bounds_for_range(range, view.input.bounds.unwrap().1, window, cx)
                .unwrap()
        })
    })
}

#[gpui::test]
fn a_click_on_a_continuation_row_places_the_caret_there(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let rows = paint(&mut visual);
    let byte = rows.panes[0].1[2].bytes.start + 4;
    let at = character_bounds(&owner, &mut visual, byte..byte).center();
    crate::git_gutter_tests::click(&mut visual, at);
    assert_eq!(primary(&owner, &visual).head, byte);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert_eq!(view.character_index_for_point(at, window, cx), Some(byte));
        });
    });
}

#[gpui::test]
fn wrapped_block_ime_coordinates_round_trip_through_the_primary_mark(cx: &mut TestAppContext) {
    let line = "abcdefghij ".repeat(14);
    let (_temp, owner, mut visual) = setup_wrap(cx, &format!("{line}\n{line}"));
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let column = rows[1].bytes.start + 4;
    let primary_byte = line.len() + 1 + column;
    select(&owner, &mut visual, column);
    visual.simulate_keystrokes("cmd-* shift-down");
    assert_eq!(primary(&owner, &visual).head, primary_byte);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ấ", None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range, primary_byte..primary_byte + 1);
            let editor = view.input.bounds.unwrap().1;
            let mark = view
                .bounds_for_range(range.clone(), editor, window, cx)
                .unwrap();
            let end = view
                .bounds_for_range(range.end..range.end, editor, window, cx)
                .unwrap();
            assert_eq!(mark.right(), end.left());
            assert_eq!(
                view.character_index_for_point(gpui::point(end.left(), end.center().y), window, cx),
                Some(range.end)
            );
        });
    });
}

#[gpui::test]
fn ime_bounds_sit_on_the_wrapped_row_of_the_mark(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    let byte = paint(&mut visual).panes[0].1[2].bytes.start + 2;
    let before = character_bounds(&owner, &mut visual, byte..byte).top();
    select(&owner, &mut visual, byte);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ấ", None, window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(byte..byte + 1));
        });
    });
    assert_eq!(
        character_bounds(&owner, &mut visual, byte..byte + 1).top(),
        before
    );
}

#[gpui::test]
fn telex_composes_on_a_continuation_row(cx: &mut TestAppContext) {
    let text = "abcdefghij ".repeat(30);
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let byte = paint(&mut visual).panes[0].1[2].bytes.start + 2;
    select(&owner, &mut visual, byte);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "â", None, window, cx);
            view.replace_and_mark_text_in_range(None, "ấ", None, window, cx);
        });
    });
    let marked = character_bounds(&owner, &mut visual, byte..byte + 1);
    let first = character_bounds(&owner, &mut visual, 0..0);
    assert!(marked.top() > first.bottom());
    draw(&mut visual);
    let marked = character_bounds(&owner, &mut visual, byte..byte + 1);
    let underline = visual.update(|window, cx| {
        let hairline = length(cx.global::<ThemeAdapter>().scales.border.hairline);
        window
            .pixel_snap_bounds(Bounds::new(
                gpui::point(marked.left(), marked.bottom() - hairline),
                size(marked.size.width, hairline),
            ))
            .scale(window.scale_factor())
    });
    let painted = quads(&mut visual, |c| c.text_primary);
    assert!(
        painted.iter().any(|quad| quad.bounds == underline),
        "expected underline at {underline:?}, painted text quads: {:?}",
        painted.iter().map(|quad| quad.bounds).collect::<Vec<_>>()
    );
    assert_eq!(crate::input::tests::state(&owner, &visual).0, text);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "ấ", window, cx);
        });
    });
    let (actual, selection) = crate::input::tests::state(&owner, &visual);
    assert_eq!(actual, format!("{}ấ{}", &text[..byte], &text[byte..]));
    assert_eq!(selection.head, byte + "ấ".len());
}

#[gpui::test]
fn a_gutter_click_on_a_wrapped_line_toggles_its_breakpoint_once(cx: &mut TestAppContext) {
    let text = format!(
        "{}\n{}\nlast\n",
        "abcdefghij ".repeat(13),
        "klmnopqrst ".repeat(10)
    );
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let painted = paint(&mut visual);
    let gutter = painted.lanes.iter().find(|lane| lane.index == 1).unwrap();
    assert!(gutter.display > 1);
    crate::git_gutter_tests::click(&mut visual, gutter.numbers.center());
    owner.read_with(&visual, |view, _| {
        let lines = &view.documents.active().unwrap().breakpoints;
        assert_eq!(lines.rows().len(), 1);
        assert!(lines.at(1).is_some());
    });
    let continuation = painted.panes[0]
        .1
        .iter()
        .find(|row| row.index == 1 && row.continuation)
        .unwrap();
    let at = character_bounds(
        &owner,
        &mut visual,
        continuation.bytes.start..continuation.bytes.start,
    );
    crate::git_gutter_tests::click(
        &mut visual,
        gpui::point(gutter.numbers.center().x, at.center().y),
    );
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().breakpoints.at(1).is_some());
    });
}

#[gpui::test]
fn clicking_the_fold_strip_on_a_wrapped_header_folds_it(cx: &mut TestAppContext) {
    let text = format!(
        "// {}\nexport function sample() {{ // {}\n    return 3;\n}}\n",
        "padding ".repeat(20),
        "width ".repeat(23),
    );
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    visual.run_until_parked();
    let first = paint(&mut visual);
    let target = first.lanes.iter().find(|lane| lane.index == 1).unwrap();
    assert!(target.display > 1);
    visual.simulate_event(gpui::MouseMoveEvent {
        position: target.fold.center(),
        ..Default::default()
    });
    let painted = paint(&mut visual);
    assert!(
        painted
            .lanes
            .iter()
            .any(|lane| lane.index == 1 && lane.chevron)
    );
    crate::git_gutter_tests::click(&mut visual, target.fold.center());
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().folds.header(1).is_some());
    });
    crate::git_gutter_tests::click(&mut visual, target.fold.center());
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().folds.is_empty());
    });
    crate::git_gutter_tests::click(&mut visual, target.fold.center());
    let hidden = text.find("return").unwrap();
    let pill = character_bounds(&owner, &mut visual, hidden..hidden + 1).center();
    visual.update(|window, cx| {
        assert!(owner.read(cx).editor_hit_at(pill, window, cx).unwrap().1);
    });
    crate::git_gutter_tests::click(&mut visual, pill);
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().folds.is_empty());
    });
}

#[gpui::test]
fn an_option_drag_block_under_wrap_uses_line_x(cx: &mut TestAppContext) {
    let text = format!("{}\n{}", "abcdefghij ".repeat(18), "0123456789".repeat(2));
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    let start = rows[1].bytes.start + 3;
    let end = rows.iter().find(|row| row.index == 1).unwrap().bytes.start + 6;
    let from = character_bounds(&owner, &mut visual, start..start).center();
    let to = character_bounds(&owner, &mut visual, end..end).center();
    let alt = gpui::Modifiers::alt();
    visual.simulate_mouse_down(from, gpui::MouseButton::Left, alt);
    visual.simulate_event(gpui::MouseMoveEvent {
        position: to,
        modifiers: alt,
        pressed_button: Some(gpui::MouseButton::Left),
        ..Default::default()
    });
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, alt);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let block = doc.views.extras.column.block_for(&doc.selections).unwrap();
        assert_eq!(block.anchor, (0, start as u32));
        assert_eq!(block.head, (1, 6));
        assert_eq!(block.set.selections[1].range(), 6..start);
    });
}

#[gpui::test]
fn the_caret_reveals_on_its_display_row(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(220));
    let (head, display) = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.viewport.borrow();
        let row = v
            .wrap
            .as_ref()
            .unwrap()
            .row_at(doc.buffer.as_ref().unwrap(), v.visible.end + 3);
        assert!(row.line == 0 && row.display >= v.visible.end);
        (row.bytes.start, row.display)
    });
    select(&owner, &mut visual, head);
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        let v = view.documents.active().unwrap().viewport.borrow();
        assert!(v.y > 0. && v.visible.contains(&display));
    });
}

#[gpui::test]
fn movement_is_unchanged_when_wrap_is_off(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(
        cx,
        format!("{}\nsecond", "abcdefghij ".repeat(30)).as_bytes(),
    );
    select(&owner, &mut visual, 3);
    visual.simulate_keystrokes("down");
    assert_eq!(primary(&owner, &visual).head, 334);
    visual.simulate_keystrokes("up");
    assert_eq!(primary(&owner, &visual).head, 3);
    visual.simulate_keystrokes("cmd-right");
    assert_eq!(primary(&owner, &visual).head, 330);
}

#[gpui::test]
fn the_setting_wraps_every_file_and_the_toggle_overrides_one_view(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, "abcdefghij ".repeat(30).as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.settings.soft_wrap = true;
        cx.notify();
    });
    draw(&mut visual);
    assert!(
        paint(&mut visual).panes[0]
            .1
            .iter()
            .any(|row| row.continuation)
    );
    visual.dispatch_action(crate::actions::SplitRight);
    visual.dispatch_action(crate::actions::ToggleSoftWrap);
    let painted = paint(&mut visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let groups = &view.documents.groups;
        let focused = groups.focused();
        let other = groups.other(focused).unwrap();
        assert_eq!(doc.views.extras.wrap.override_on, Some(false));
        assert_eq!(doc.view_of(other).extras.wrap.override_on, None);
        for (pane, rows) in painted.panes {
            assert_eq!(rows.iter().any(|row| row.continuation), pane == other);
        }
    });
    visual.dispatch_action(crate::actions::ToggleSoftWrap);
    let painted = paint(&mut visual);
    assert_eq!(painted.panes.len(), 2);
    for (_, rows) in painted.panes {
        assert!(rows.iter().any(|row| row.continuation));
    }
}

#[gpui::test]
fn large_files_never_wrap(cx: &mut TestAppContext) {
    use crate::state::{actions::ActionId, file_policy::FILE_THRESHOLDS};

    let (_temp, owner, mut visual) = setup_wrap(cx, &"abcdefghij ".repeat(30));
    owner.update(&mut visual, |view, cx| {
        view.settings.soft_wrap = true;
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.mode = FILE_THRESHOLDS.mode(FILE_THRESHOLDS.large_file_bytes + 1);
        cx.notify();
    });
    assert!(
        paint(&mut visual).panes[0]
            .1
            .iter()
            .all(|row| !row.continuation)
    );
    owner.read_with(&visual, |view, _| {
        assert!(
            !ActionId::ToggleSoftWrap
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .wrap
                .is_none()
        );
    });
}

#[gpui::test]
fn a_column_block_from_a_continuation_row_types_on_every_logical_line(cx: &mut TestAppContext) {
    let line = "abcdefghij ".repeat(14);
    let original = format!("{line}\nx\n{line}");
    let (_temp, owner, mut visual) = setup_wrap(cx, &original);
    let painted = paint(&mut visual);
    let column = painted.panes[0].1[2].bytes.start + 4;
    assert!(painted.panes[0].1[2].continuation);
    select(&owner, &mut visual, column);
    visual.simulate_keystrokes("cmd-* shift-down shift-down");
    visual.simulate_input("Z");
    let padded = format!("x{}Z", " ".repeat(column - 1));
    let typed = format!("{}Z{}", &line[..column], &line[column..]);
    assert_eq!(
        crate::input::tests::state(&owner, &visual).0,
        format!("{typed}\n{padded}\n{typed}")
    );
    let painted = paint(&mut visual);
    let rows = &painted.panes[0].1;
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.viewport.borrow();
        assert_eq!(rows.len(), v.wrap.as_ref().unwrap().display_rows());
    });
    let padded_rows: Vec<_> = rows.iter().filter(|row| row.index == 1).collect();
    assert!(padded_rows.len() > 1 && !padded_rows[0].continuation);
    let numbers: Vec<_> = painted.numbers.iter().map(|(_, index, _)| *index).collect();
    assert_eq!(numbers, [0, 1, 2]);
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(crate::input::tests::state(&owner, &visual).0, original);
}

#[gpui::test]
fn split_panes_keep_their_own_wrap_and_folds_through_an_edit_in_the_other(cx: &mut TestAppContext) {
    let long = "abcdefghij ".repeat(30);
    let text = format!("top\nfunction f() {{\n  {long}\n  body();\n}}\nafter();\n");
    let (_temp, owner, mut visual) = setup_wrap(cx, &text);
    visual.simulate_resize(size(length(1250.), length(560.)));
    visual.dispatch_action(crate::actions::SplitRight);
    visual.dispatch_action(crate::actions::ToggleSoftWrap);
    visual.dispatch_action(crate::actions::FocusPreviousSplit);
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: buffer.line_to_byte(2) - 1,
                end: buffer.line_to_byte(4) - 1,
                closer: None,
            }
        ));
        cx.notify();
    });
    draw(&mut visual);
    let (left, right) = owner.read_with(&visual, |view, _| {
        let groups = &view.documents.groups;
        (groups.focused(), groups.other(groups.focused()).unwrap())
    });
    visual.dispatch_action(crate::actions::FocusNextSplit);
    select(&owner, &mut visual, 0);
    visual.simulate_input(&long);
    visual.simulate_keystrokes("enter");
    let painted = paint(&mut visual);
    let rows = |pane| &painted.panes.iter().find(|(id, _)| *id == pane).unwrap().1;
    let lines = |pane| {
        let mut lines: Vec<_> = rows(pane).iter().map(|row| row.index).collect();
        lines.dedup();
        lines
    };
    assert_eq!(lines(left), [0, 1, 2, 5, 6, 7]);
    assert!(
        rows(left)
            .iter()
            .any(|row| row.index == 0 && row.continuation)
    );
    let header = rows(left).iter().rfind(|row| row.index == 2).unwrap();
    assert!(header.placeholder);
    assert_eq!(lines(right), [0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(rows(right).iter().all(|row| !row.continuation));
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.view_of(left).viewport.borrow();
        assert_eq!(rows(left).len(), v.wrap.as_ref().unwrap().display_rows());
        assert!(doc.view_of(right).viewport.borrow().wrap.is_none());
    });
}

/// Every fourth line is long enough to wrap; every line starts with a tab, so
/// each one runs the full measurement scan.
fn tabbed_text(lines: usize) -> String {
    (0..lines)
        .map(|i| {
            if i % 4 == 0 {
                format!("\t{}\n", "lorem ipsum ".repeat(18))
            } else {
                format!("\tvalue_{i};\n")
            }
        })
        .collect()
}

fn line_height(owner: &Entity<Foundation>, visual: &VisualTestContext) -> f32 {
    owner.read_with(visual, |_, cx| {
        cx.global::<ThemeAdapter>().scales.typography.code_md.line
    })
}

/// Scroll the active view so `line` is the top row, without painting.
fn scroll_to_line(owner: &Entity<Foundation>, visual: &mut VisualTestContext, line: usize) {
    let height = line_height(owner, visual);
    owner.update(visual, |view, cx| {
        let y = {
            let doc = view.documents.active().unwrap();
            let v = doc.viewport.borrow();
            v.wrap.as_ref().unwrap().first_display(line) as f32 * height
        };
        view.scroll_editor(0., y, cx);
    });
}

fn complete(owner: &Entity<Foundation>, visual: &VisualTestContext, pane: Option<GroupId>) -> bool {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let pane = pane.unwrap_or(doc.views.live);
        let v = doc.view_of(pane).viewport.borrow();
        v.wrap.as_ref().unwrap().is_complete()
    })
}

/// Paint until every listed pane's map is measured, returning the frame count.
fn draw_until_complete(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    panes: &[Option<GroupId>],
) -> usize {
    let mut frames = 0;
    while !panes.iter().all(|&pane| complete(owner, visual, pane)) {
        assert!(frames < 2_000, "the wrap map never completed");
        draw(visual);
        frames += 1;
    }
    frames
}

/// The whole-document measurement at the pane's current key.
fn full_build(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    pane: Option<GroupId>,
) -> crate::state::wrap::WrapMap {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let pane = pane.unwrap_or(doc.views.live);
        let v = doc.view_of(pane).viewport.borrow();
        let key = v.wrap.as_ref().unwrap().key();
        let mut glyph = |_: &str| -> f32 { unreachable!("the fixture is ASCII") };
        crate::state::wrap::WrapMap::build(
            doc.buffer.as_ref().unwrap(),
            &crate::state::folds::DisplayMap::default(),
            key.width,
            &mut crate::state::wrap::Width {
                cell: key.cell,
                tab_width: key.tab_width,
                glyph: &mut glyph,
                extra_before: None,
            },
            key,
        )
    })
}

fn assert_matches_full_build(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    pane: Option<GroupId>,
) {
    let full = full_build(owner, visual, pane);
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let pane = pane.unwrap_or(doc.views.live);
        let v = doc.view_of(pane).viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        assert_eq!(map.display_rows(), full.display_rows());
        assert!(map.rows(buffer, 0..usize::MAX) == full.rows(buffer, 0..usize::MAX));
    });
}

/// A tab-indented file shown from `top`, then widened, so only the rows
/// around the viewport are measured at the new width.
/// The resize paints the frame at the new width; no later frame has run.
fn widened(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut visual) = setup_wrap(cx, &tabbed_text(20_000));
    scroll_to_line(&owner, &mut visual, 10_000);
    draw(&mut visual);
    let width = |owner: &Entity<Foundation>, visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            let doc = view.documents.active().unwrap();
            doc.viewport.borrow().wrap.as_ref().unwrap().key().width
        })
    };
    let before = width(&owner, &visual);
    visual.simulate_resize(size(length(900.), length(460.)));
    assert!(width(&owner, &visual) > before);
    assert!(!complete(&owner, &visual, None));
    (temp, owner, visual)
}

#[gpui::test]
fn a_width_change_measures_only_the_rows_around_the_viewport(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &tabbed_text(20_000));
    scroll_to_line(&owner, &mut visual, 10_000);
    draw(&mut visual);
    crate::state::wrap::take_scanned();
    visual.simulate_resize(size(length(900.), length(460.)));
    let scanned = crate::state::wrap::take_scanned();
    let line = line_height(&owner, &visual);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let v = doc.viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        let screen = (v.height / line).ceil() as usize + 1;
        assert!(
            scanned >= screen && scanned <= 6 * screen,
            "{scanned} lines measured for a {screen}-row screen"
        );
        assert!(!map.is_complete());
        let top = map.row_at(buffer, (v.y / line).ceil() as usize);
        assert_eq!(top.line, 10_000);
    });
}

#[gpui::test]
fn later_frames_complete_the_map_to_the_full_build(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let frames = draw_until_complete(&owner, &mut visual, &[None]);
    assert!(frames > 1, "completion took {frames} frame");
    assert_matches_full_build(&owner, &visual, None);
}

#[gpui::test]
fn the_top_text_stays_put_while_chunks_land_above_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let line = line_height(&owner, &visual);
    let top = |owner: &Entity<Foundation>, visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            let doc = view.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let v = doc.viewport.borrow();
            let row = v
                .wrap
                .as_ref()
                .unwrap()
                .row_at(buffer, (v.y / line).ceil() as usize);
            (
                row.bytes.start,
                v.y - row.display as f32 * line,
                row.display,
            )
        })
    };
    let (byte, remainder, before) = top(&owner, &visual);
    while !complete(&owner, &visual, None) {
        draw(&mut visual);
        let (now, offset, _) = top(&owner, &visual);
        assert_eq!(now, byte);
        assert!((offset - remainder).abs() < 0.5, "{offset} vs {remainder}");
    }
    let (_, _, after) = top(&owner, &visual);
    assert!(after > before, "no rows landed above the top text");
}

#[gpui::test]
fn edits_during_completion_match_the_full_build(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            let byte = |view: &Foundation, line| {
                let doc = view.documents.active().unwrap();
                doc.buffer.as_ref().unwrap().line_to_byte(line) + 1
            };
            let edits = [
                (
                    10_001,
                    "lorem ipsum lorem ipsum lorem ipsum lorem ipsum lorem\n\t",
                ),
                (
                    17_000,
                    "ipsum lorem ipsum lorem ipsum lorem ipsum lorem ipsum lorem\n",
                ),
                (
                    2_000,
                    "\n\n\tlorem ipsum lorem ipsum lorem ipsum lorem ipsum lorem ipsum",
                ),
            ];
            for (line, text) in edits {
                let at = byte(view, line);
                view.select_at(at, false, false, cx);
                view.replace_text_in_range(None, text, window, cx);
            }
            let start = byte(view, 12_000);
            let end = byte(view, 12_003);
            view.select_at(start, false, false, cx);
            view.select_at(end, true, false, cx);
            view.replace_text_in_range(None, "joined", window, cx);
        });
    });
    assert!(!complete(&owner, &visual, None));
    draw_until_complete(&owner, &mut visual, &[None]);
    assert_matches_full_build(&owner, &visual, None);
}

#[gpui::test]
fn down_on_a_pending_wrapped_line_moves_within_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let (primary_byte, start) = owner.read_with(&visual, |view, _| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        (
            buffer.line_to_byte(10_001) + 1,
            buffer.line_to_byte(15_000) + 1,
        )
    });
    // The second caret sits far below the measured rows, where no reveal reaches.
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.selections = SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(primary_byte),
                tempest_text::Selection::caret(start),
            ],
        };
    });
    visual.simulate_keystrokes("down");
    let full = full_build(&owner, &visual, None);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let head = doc.selections.selections[1].head;
        let row = full.locate(buffer, start, Affinity::Downstream);
        let next = full.row_at(buffer, row.display + 1);
        assert_eq!(next.line, 15_000);
        assert!(
            next.bytes.contains(&head),
            "{head} outside {:?}",
            next.bytes
        );
    });
}

/// The editor's text origin and the full build's first display row of `line`.
fn text_origin(owner: &Entity<Foundation>, visual: &mut VisualTestContext) -> (f32, f32) {
    let byte = owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        doc.buffer.as_ref().unwrap().line_to_byte(10_001)
    });
    let at = character_bounds(owner, visual, byte..byte);
    let top = owner.read_with(visual, |view, cx| {
        let scales = &cx.global::<ThemeAdapter>().scales;
        f32::from(view.input.bounds.unwrap().1.top()) + scales.space.step_1
    });
    (f32::from(at.left()), top)
}

#[gpui::test]
fn a_hit_test_in_a_pending_region_lands_on_its_wrapped_row(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let (left, top) = text_origin(&owner, &mut visual);
    let line = line_height(&owner, &visual);
    scroll_to_line(&owner, &mut visual, 15_000);
    let at = gpui::point(length(left + 1.), length(top + 1.5 * line));
    let hit = visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.character_index_for_point(at, window, cx)
        })
    });
    let full = full_build(&owner, &visual, None);
    owner.read_with(&visual, |view, _| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        let row = full.row_at(buffer, full.first_display(15_000) + 1);
        assert_eq!(row.line, 15_000);
        let hit = hit.unwrap();
        assert!(
            (row.bytes.start..=row.bytes.end).contains(&hit),
            "{hit} outside {:?}",
            row.bytes
        );
    });
}

#[gpui::test]
fn ime_bounds_on_a_pending_line_sit_on_its_wrapped_row(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let (_, top) = text_origin(&owner, &mut visual);
    let line = line_height(&owner, &visual);
    let full = full_build(&owner, &visual, None);
    let byte = owner.read_with(&visual, |view, _| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        full.row_at(buffer, full.first_display(15_000) + 1)
            .bytes
            .start
            + 2
    });
    scroll_to_line(&owner, &mut visual, 15_000);
    select(&owner, &mut visual, byte);
    let bounds = character_bounds(&owner, &mut visual, byte..byte);
    assert!(
        (f32::from(bounds.top()) - (top + line)).abs() < 0.5,
        "caret top {:?} vs second row {}",
        bounds.top(),
        top + line
    );
}

#[gpui::test]
fn a_gutter_click_in_a_pending_region_toggles_the_clicked_line(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let x = paint(&mut visual).lanes[0].numbers.center().x;
    let (_, top) = text_origin(&owner, &mut visual);
    let line = line_height(&owner, &visual);
    scroll_to_line(&owner, &mut visual, 15_000);
    let full = full_build(&owner, &visual, None);
    let rows = full.first_display(15_001) - full.first_display(15_000);
    assert!(rows > 1);
    crate::git_gutter_tests::click(
        &mut visual,
        gpui::point(x, length(top + (rows as f32 + 0.5) * line)),
    );
    owner.read_with(&visual, |view, _| {
        let lines = &view.documents.active().unwrap().breakpoints;
        assert_eq!(lines.rows().len(), 1);
        assert!(lines.at(15_001).is_some());
    });
}

#[gpui::test]
fn a_column_block_types_on_every_line_while_the_map_completes(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    let painted = paint(&mut visual);
    let continuation = painted.panes[0]
        .1
        .iter()
        .find(|row| row.continuation && row.index % 4 == 0)
        .unwrap();
    let index = continuation.index;
    let byte = continuation.bytes.start + 4;
    let (start, before) = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        (buffer.line_to_byte(index), buffer.serialize())
    });
    assert!(!complete(&owner, &visual, None));
    select(&owner, &mut visual, byte);
    visual.simulate_keystrokes("cmd-* shift-down shift-down");
    visual.simulate_input("Z");
    let text = crate::input::tests::state(&owner, &visual).0;
    let lines: Vec<_> = text.lines().skip(index).take(3).collect();
    let column = byte - start;
    assert_eq!(&lines[0][column..column + 1], "Z");
    assert!(lines[1].ends_with('Z') && lines[2].ends_with('Z'));
    draw_until_complete(&owner, &mut visual, &[None]);
    assert_matches_full_build(&owner, &visual, None);
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(crate::input::tests::state(&owner, &visual).0, before);
}

#[gpui::test]
fn scrollbar_marks_follow_the_rows_as_they_are_measured(cx: &mut TestAppContext) {
    use crate::state::diagnostics::{Diagnostic, Severity};

    let (_temp, owner, mut visual) = widened(cx);
    let full = full_build(&owner, &visual, None);
    let row = owner.read_with(&visual, |view, _| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        full.row_at(buffer, full.first_display(15_000) + 1)
    });
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = Arc::new(vec![Diagnostic::local(
            tempest_lsp::lifecycle::ServerId(0),
            row.bytes.start + 1..row.bytes.start + 2,
            Severity::Warning,
            "wrap fixture",
            None,
            "diagnostic on a pending continuation".into(),
        )]);
        doc.diagnostics.revision += 1;
        cx.notify();
    });
    draw(&mut visual);
    let first = owner.read_with(&visual, |view, _| view.problems.borrow().marks_computations);
    draw_until_complete(&owner, &mut visual, &[None]);
    draw(&mut visual);
    let (computations, mark_y) = visual.update(|window, cx| {
        let view = owner.read(cx);
        let v = view.documents.active().unwrap().viewport.borrow();
        let (_, editor) = view.input.bounds.unwrap();
        let s = &cx.global::<ThemeAdapter>().scales;
        let height = v.height - s.metric.scrollbar_inset * 2.;
        let projected = (row.display as f32 / full.display_rows() as f32 * height).floor();
        (
            view.problems.borrow().marks_computations,
            (f32::from(editor.top()) + s.space.step_1 + s.metric.scrollbar_inset + projected)
                * window.scale_factor(),
        )
    });
    assert!(computations > first);
    let marks = quads(&mut visual, |c| c.diag_warning);
    assert!(
        marks
            .iter()
            .any(|mark| (mark.bounds.origin.y.as_f32() - mark_y).abs() < 0.1),
        "no mark at {mark_y}"
    );
}

#[gpui::test]
fn a_parked_pane_completes_through_an_edit_in_the_other_split(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &tabbed_text(20_000));
    visual.simulate_resize(size(length(1250.), length(530.)));
    visual.dispatch_action(crate::actions::SplitRight);
    draw(&mut visual);
    let line = line_height(&owner, &visual);
    let (left, right) = owner.read_with(&visual, |view, _| {
        let order = view.documents.groups.order();
        assert_eq!(view.documents.groups.focused(), order[1]);
        (order[0], order[1])
    });
    owner.update(&mut visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let mut v = doc.view_of(left).viewport.borrow_mut();
        let y = v.wrap.as_ref().unwrap().first_display(10_000) as f32 * line;
        v.scroll_to(0., y);
        cx.notify();
    });
    draw(&mut visual);
    assert!(!complete(&owner, &visual, Some(left)));
    let top = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        doc.view_of(left).viewport.borrow().top_text.unwrap()
    });
    let insertion = format!("{}\n", "inserted ".repeat(40)).repeat(3);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.select_at(0, false, false, cx);
            view.replace_text_in_range(None, &insertion, window, cx);
        });
    });
    draw(&mut visual);
    assert!(!complete(&owner, &visual, Some(left)));
    draw_until_complete(&owner, &mut visual, &[Some(left), Some(right)]);
    assert_matches_full_build(&owner, &visual, Some(left));
    assert_matches_full_build(&owner, &visual, Some(right));
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let v = doc.view_of(left).viewport.borrow();
        let row = v
            .wrap
            .as_ref()
            .unwrap()
            .row_at(doc.buffer.as_ref().unwrap(), (v.y / line).ceil() as usize);
        assert_eq!(row.bytes.start, top.0 + insertion.len());
        assert!((v.y - row.display as f32 * line - top.1).abs() < 0.5);
    });
}

#[gpui::test]
fn a_composing_pane_completes_its_map_and_then_requests_no_frames(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = widened(cx);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiê", None, window, cx);
        })
    });
    visual.run_until_parked();
    draw_until_complete(&owner, &mut visual, &[None]);
    assert_matches_full_build(&owner, &visual, None);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert!(view.marked_text_range(window, cx).is_some());
        });
        window.simulate_next_frame(app);
    });
    draw(&mut visual);
    let requested = visual.update(|window, app| window.simulate_next_frame(app));
    assert_eq!(requested, 0, "a complete map still requested frames");
}

/// One line that wraps to several screens of rows, then short lines that each wrap.
fn long_line_text() -> String {
    let mut text = format!("{}\n", "lorem ipsum ".repeat(1_500));
    text.push_str(&format!("{}\n", "dolor sit amet ".repeat(6)).repeat(200));
    text
}

#[gpui::test]
fn a_width_change_deep_inside_a_long_line_measures_the_visible_lines_below_it(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup_wrap(cx, &long_line_text());
    draw_until_complete(&owner, &mut visual, &[None]);
    let line = line_height(&owner, &visual);
    owner.update(&mut visual, |view, cx| {
        let y = {
            let doc = view.documents.active().unwrap();
            let v = doc.viewport.borrow();
            let screen = (v.height / line).ceil() as usize;
            (v.wrap.as_ref().unwrap().first_display(1) - screen / 3) as f32 * line
        };
        view.scroll_editor(0., y, cx);
    });
    draw(&mut visual);
    visual.simulate_resize(size(length(600.), length(460.)));
    let full = full_build(&owner, &visual, None);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let v = doc.viewport.borrow();
        let map = v.wrap.as_ref().unwrap();
        let screen = (v.height / line).ceil() as usize + 1;
        assert!(
            full.first_display(1) >= 5 * screen,
            "the long line wraps to only {} rows",
            full.first_display(1)
        );
        assert!(!map.is_complete());
        let visible = (v.y / line).floor() as usize..((v.y + v.height) / line).ceil() as usize;
        assert_eq!(map.row_at(buffer, visible.start).line, 0);
        assert!(
            visible.end > full.first_display(3),
            "no wrapped line below the long line is visible"
        );
        assert_eq!(
            map.rows(buffer, visible.clone()),
            full.rows(buffer, visible)
        );
    });
}
