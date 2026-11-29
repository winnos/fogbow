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
