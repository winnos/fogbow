use crate::{
    foundation::Foundation,
    input::tests::setup,
    state::{
        editor_groups::{Axis, GroupId},
        folds::Fold,
    },
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, size,
};
use std::{cell::RefCell, ops::Range};
use tempest_text::{Change, EditKind, Transaction};

pub(crate) struct PaintedHeader {
    pub line: usize,
    pub number: String,
    pub bytes: Vec<Range<usize>>,
}

type Panes = Vec<(GroupId, Vec<PaintedHeader>)>;
thread_local! {
    static PAINT: RefCell<Option<Panes>> = const { RefCell::new(None) };
}

pub(crate) fn observe_rows(pane: GroupId, rows: impl FnOnce() -> Vec<PaintedHeader>) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(panes) = paint {
            panes.push((pane, rows()));
        }
    });
}

#[derive(Default)]
struct Clips {
    panels: Vec<(GroupId, f32)>,
    text: Vec<(GroupId, usize, f32, f32)>,
}
thread_local! {
    static CLIPS: RefCell<Option<Clips>> = const { RefCell::new(None) };
}

pub(crate) fn observe_panel(pane: GroupId, top: Pixels) {
    CLIPS.with_borrow_mut(|clips| {
        if let Some(clips) = clips {
            clips.panels.push((pane, f32::from(top)));
        }
    });
}

/// Records where a text row or line number paints and the top of the clip it paints under.
pub(crate) fn observe_text(pane: GroupId, line: usize, y: Pixels, window: &gpui::Window) {
    CLIPS.with_borrow_mut(|clips| {
        if let Some(clips) = clips {
            let clip = window.content_mask().bounds.origin.y;
            clips.text.push((pane, line, f32::from(y), f32::from(clip)));
        }
    });
}

fn paint_clips(visual: &mut VisualTestContext) -> Clips {
    CLIPS.replace(Some(Clips::default()));
    paint(visual);
    CLIPS.take().unwrap()
}

/// Every pane with pinned headers keeps scrolled text out of the inset above them.
fn assert_nothing_above_the_stack(clips: &Clips, panes: usize) {
    assert_eq!(clips.panels.len(), panes);
    for &(pane, panel_top) in &clips.panels {
        let rows: Vec<_> = clips.text.iter().filter(|row| row.0 == pane).collect();
        assert!(
            rows.iter().any(|row| row.2 < panel_top),
            "a scrolled row must start above the stack in pane {pane:?}"
        );
        for &&(_, line, y, clip) in &rows {
            assert!(
                y.max(clip) >= panel_top,
                "line {line} shows from {} above the stack top {panel_top} in pane {pane:?}",
                y.max(clip)
            );
        }
    }
}

fn paint(visual: &mut VisualTestContext) -> Panes {
    PAINT.replace(Some(Vec::new()));
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    PAINT.take().unwrap()
}

fn source() -> String {
    format!(
        "class Receiver {{\n  read() {{\n    if (ready) {{\n{}    }}\n  }}\n}}\n{}",
        "      take();\n".repeat(30),
        "tick();\n".repeat(80),
    )
}

fn opened(
    cx: &mut TestAppContext,
    source: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut visual) = setup(cx, source.as_bytes());
    visual.simulate_resize(size(length(780.), length(460.)));
    paint(&mut visual);
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
    });
    (temp, owner, visual)
}

fn scroll(owner: &Entity<Foundation>, visual: &mut VisualTestContext, row: usize) {
    owner.update(visual, |view, cx| {
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        view.scroll_editor(0., row as f32 * line, cx);
    });
}

fn lines(panes: &Panes) -> Vec<usize> {
    assert_eq!(panes.len(), 1);
    panes[0].1.iter().map(|row| row.line).collect()
}

fn position(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    x: f32,
    row: usize,
) -> Point<Pixels> {
    owner.read_with(visual, |view, cx| {
        let scales = &cx.global::<ThemeAdapter>().scales;
        let origin = view.input.bounds.unwrap().1.origin;
        point(
            origin.x + length(x),
            origin.y
                + length(scales.space.step_1 + (row as f32 + 0.5) * scales.typography.code_md.line),
        )
    })
}

fn click(visual: &mut VisualTestContext, position: Point<Pixels>, modifiers: Modifiers) {
    visual.simulate_mouse_down(position, MouseButton::Left, modifiers);
    visual.simulate_mouse_up(position, MouseButton::Left, modifiers);
}

#[gpui::test]
fn sticky_lines_pin_declaration_text_through_lens_rows(cx: &mut TestAppContext) {
    let text = source().replacen(
        "class Receiver",
        &format!("class Receiver /* {} */", "long ".repeat(36)),
        1,
    );
    let (_temp, owner, mut visual) = opened(cx, &text);
    for wrapped in [false, true] {
        owner.update(&mut visual, |view, cx| {
            let pane = view.documents.groups.focused();
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.views.extras.wrap.override_on = Some(wrapped);
            doc.set_view_lens_lines(pane, vec![0, 1, 2, 8]);
            cx.notify();
        });
        paint(&mut visual);
        let lens = owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            let v = doc.viewport.borrow();
            v.wrap.as_ref().map_or_else(
                || doc.folds.map().to_display(8),
                |wrap| wrap.first_display(8),
            ) - 1
        });
        scroll(&owner, &mut visual, lens);
        let pinned = paint(&mut visual);
        assert_eq!(lines(&pinned), [0, 1, 2]);
        assert!(pinned[0].1.iter().all(|header| !header.bytes.is_empty()));
        let method = position(&owner, &visual, 140., 1);
        click(&mut visual, method, Modifiers::default());
        paint(&mut visual);
        owner.read_with(&visual, |view, cx| {
            let doc = view.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            assert_eq!(doc.selections.selections[0].head, buffer.line_to_byte(1));
            let v = doc.viewport.borrow();
            let method_display = v.wrap.as_ref().map_or_else(
                || doc.folds.map().to_display(1),
                |wrap| wrap.first_display(1),
            );
            let height = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
            assert_eq!(v.y, method_display as f32 * height);
        });
    }
}

#[gpui::test]
fn three_nested_headers_pin_while_scrolling(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    assert!(lines(&paint(&mut visual)).is_empty());
    scroll(&owner, &mut visual, 8);
    let panes = paint(&mut visual);
    assert_eq!(lines(&panes), [0, 1, 2]);
    assert_eq!(
        panes[0]
            .1
            .iter()
            .map(|row| row.number.as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3"]
    );
    scroll(&owner, &mut visual, 45);
    assert!(lines(&paint(&mut visual)).is_empty());
}

#[gpui::test]
fn clicking_a_sticky_line_scrolls_to_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    let at = position(&owner, &visual, 120., 1);
    click(&mut visual, at, Modifiers::default());
    assert!(lines(&paint(&mut visual)).is_empty());
    owner.read_with(&visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let start = doc.buffer.as_ref().unwrap().line_to_byte(1);
        assert_eq!(
            doc.selections.selections[0],
            tempest_text::Selection::caret(start)
        );
        assert_eq!(
            doc.viewport.borrow().y,
            cx.global::<ThemeAdapter>().scales.typography.code_md.line
        );
    });
}

#[gpui::test]
fn a_click_on_a_sticky_line_does_not_move_the_caret_underneath(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    let at = position(&owner, &visual, 120., 2);
    click(&mut visual, at, Modifiers::shift());
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let header = doc.buffer.as_ref().unwrap().line_to_byte(2);
        assert_eq!(
            doc.selections.selections[0],
            tempest_text::Selection::caret(header)
        );
    });
}

#[gpui::test]
fn a_gutter_press_on_a_sticky_row_does_not_toggle_a_breakpoint(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    owner.read_with(&visual, |view, _| assert!(view.can_toggle_breakpoint()));
    let gutter = owner.read_with(&visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let a = cx.global::<ThemeAdapter>();
        let lanes = view.gutter_lanes(Some(doc), doc.buffer.as_ref().unwrap().line_count(), 8., a);
        let gutter = lanes.hits(false).breakpoint;
        (gutter.start + gutter.end) / 2.
    });
    // Prove this x hits the breakpoint lane on the first uncovered row.
    let at = position(&owner, &visual, gutter, 3);
    click(&mut visual, at, Modifiers::default());
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.breakpoints.rows()[0].row, 11);
    });
    let at = position(&owner, &visual, gutter, 1);
    click(&mut visual, at, Modifiers::default());
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.breakpoints.rows().len(), 1);
        assert_eq!(doc.breakpoints.rows()[0].row, 11);
        assert_eq!(
            doc.selections.selections[0].head,
            doc.buffer.as_ref().unwrap().line_to_byte(1)
        );
    });
}

#[gpui::test]
fn sticky_headers_are_highlighted(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    let panes = paint(&mut visual);
    assert_eq!(lines(&panes), [0, 1, 2]);
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let desired = doc.syntax.desired();
        assert!(doc.syntax.ready(doc.version, &desired));
        let buffer = doc.buffer.as_ref().unwrap();
        for row in &panes[0].1 {
            assert_eq!(row.bytes.len(), 1);
            let bytes = &row.bytes[0];
            assert!(
                desired
                    .iter()
                    .any(|range| range.start <= bytes.start && range.end >= bytes.end)
            );
            assert!(
                doc.syntax
                    .spans
                    .iter()
                    .any(|span| bytes.contains(&span.range.start))
            );
        }
        assert!(
            !desired
                .iter()
                .any(|range| range.contains(&buffer.line_to_byte(4)))
        );
    });
}

#[gpui::test]
fn typing_keeps_the_sticky_stack(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let transaction = Transaction::new(
            vec![Change::new(0..0, "\n")],
            doc.selections.clone(),
            doc.selections.clone(),
        );
        doc.apply(&transaction, EditKind::Isolated, Default::default())
            .unwrap();
        assert!(doc.syntax.tree(doc.version).is_none());
        assert_eq!(doc.viewport.borrow().sticky.bytes[0], 1);
        cx.notify();
    });
    assert_eq!(lines(&paint(&mut visual)), [1, 2, 3]);
    visual.run_until_parked();
    assert_eq!(lines(&paint(&mut visual)), [1, 2, 3]);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
    });
}

#[gpui::test]
fn upward_reveal_keeps_the_caret_below_pinned_headers(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    owner.update(&mut visual, |view, cx| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        view.select_at(buffer.line_to_byte(11), false, false, cx);
    });
    paint(&mut visual);
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    visual.simulate_keystrokes("up");
    paint(&mut visual);
    owner.read_with(&visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(buffer.byte_to_line(doc.selections.selections[0].head), 10);
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        let viewport = doc.viewport.borrow();
        assert!(viewport.y + viewport.top_inset <= 10. * line);
    });
}

#[gpui::test]
fn a_folded_header_stays_pinned(cx: &mut TestAppContext) {
    let source = source().replacen(
        "    if (ready) {\n",
        "    if (ready) { const pending = [\n      1,\n      2,\n    ];\n",
        1,
    );
    let (_temp, owner, mut visual) = opened(cx, &source);
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: buffer.line_to_byte(3) - 1,
                end: buffer.line_to_byte(6) - 1,
                closer: None,
            }
        ));
        cx.notify();
    });
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.map().is_hidden(3));
        assert!(doc.folds.header(2).is_some());
    });
}

#[gpui::test]
fn a_wrapped_header_shows_its_first_row_only(cx: &mut TestAppContext) {
    let source = source().replace(
        "  read()",
        &format!("  read({}last = 0)", "argument = 0, ".repeat(20)),
    );
    let (_temp, owner, mut visual) = opened(cx, &source);
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.views.extras.wrap.override_on = Some(true);
        cx.notify();
    });
    paint(&mut visual);
    let (display, first) = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let viewport = doc.viewport.borrow();
        let wrap = viewport.wrap.as_ref().unwrap();
        let first = wrap.row_at(buffer, wrap.first_display(1));
        assert!(first.first && !first.last);
        (wrap.first_display(8), first.bytes)
    });
    scroll(&owner, &mut visual, display);
    let panes = paint(&mut visual);
    assert_eq!(lines(&panes), [0, 1, 2]);
    assert_eq!(panes[0].1[1].bytes, [first]);
}

#[gpui::test]
fn the_settings_turn_sticky_lines_off_and_cap_them(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 1, 2]);
    owner.update(&mut visual, |view, cx| {
        view.settings.sticky_lines_max = 2;
        cx.notify();
    });
    assert_eq!(lines(&paint(&mut visual)), [0, 1]);
    owner.update(&mut visual, |view, cx| {
        view.settings.sticky_lines = false;
        cx.notify();
    });
    assert!(lines(&paint(&mut visual)).is_empty());
    owner.update(&mut visual, |view, cx| {
        view.settings.sticky_lines = true;
        view.set_editor_aids_enabled(false, cx);
    });
    assert!(lines(&paint(&mut visual)).is_empty());
}

#[gpui::test]
fn each_split_pane_has_its_own_stack(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll(&owner, &mut visual, 8);
    let original = paint(&mut visual)[0].0;
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.split_editor_group(Axis::Horizontal, window, cx)
        })
    });
    paint(&mut visual);
    scroll(&owner, &mut visual, 45);
    let panes = paint(&mut visual);
    assert_eq!(panes.len(), 2);
    assert_eq!(
        panes
            .iter()
            .find(|(pane, _)| *pane == original)
            .unwrap()
            .1
            .len(),
        3
    );
    assert!(
        panes
            .iter()
            .find(|(pane, _)| *pane != original)
            .unwrap()
            .1
            .is_empty()
    );
}

#[gpui::test]
fn a_folded_region_above_the_top_line_maps_the_stack_through_the_fold(cx: &mut TestAppContext) {
    let source = format!(
        "class Receiver {{\n  first() {{\n    //#region setup\n{}    //#endregion\n  }}\n  second() {{\n{}  }}\n}}\n{}",
        "    a();\n".repeat(30),
        "    b();\n".repeat(30),
        "tick();\n".repeat(80),
    );
    let (_temp, owner, mut visual) = opened(cx, &source);
    scroll(&owner, &mut visual, 10);
    assert_eq!(lines(&paint(&mut visual)), [0, 1]);
    scroll(&owner, &mut visual, 0);
    owner.update(&mut visual, |view, cx| {
        let start = source.find("//#region").unwrap();
        view.select_at(start, false, false, cx);
    });
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.folds.header(2).is_some());
        assert!(doc.folds.map().is_hidden(10));
    });
    scroll(&owner, &mut visual, 8);
    assert_eq!(lines(&paint(&mut visual)), [0, 35]);
}

#[gpui::test]
fn a_wrapped_header_above_the_measured_rows_shows_its_first_row_only(cx: &mut TestAppContext) {
    let source = format!(
        "class Receiver {{\n  read({}last = 0) {{\n    if (ready) {{\n{}    }}\n  }}\n}}\n",
        "argument = 0, ".repeat(20),
        "      take();\n".repeat(30_000),
    );
    let (_temp, owner, mut visual) = opened(cx, &source);
    owner.update(&mut visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.views.extras.wrap.override_on = Some(true);
        cx.notify();
    });
    paint(&mut visual);
    let deep = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        doc.buffer.as_ref().unwrap().line_to_byte(20_000)
    });
    owner.update(&mut visual, |view, cx| {
        view.select_at(deep, false, false, cx)
    });
    scroll(&owner, &mut visual, 20_000);
    paint(&mut visual);
    // The resize paints the first frame at the new width.
    PAINT.replace(Some(Vec::new()));
    visual.simulate_resize(size(length(900.), length(460.)));
    let panes = PAINT.take().unwrap();
    let (complete, first) = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let viewport = doc.viewport.borrow();
        let wrap = viewport.wrap.as_ref().unwrap();
        (wrap.is_complete(), wrap.first_display(1))
    });
    assert!(!complete);
    let mut frames = 0;
    while !owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        doc.viewport.borrow().wrap.as_ref().unwrap().is_complete()
    }) {
        assert!(frames < 2_000);
        paint(&mut visual);
        frames += 1;
    }
    let expected = owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let viewport = doc.viewport.borrow();
        let wrap = viewport.wrap.as_ref().unwrap();
        let row = wrap.row_at(buffer, wrap.first_display(1));
        assert!(row.first && !row.last);
        row.bytes
    });
    assert_eq!(first, 1);
    assert_eq!(lines(&panes), [0, 1, 2]);
    assert_eq!(panes[0].1[1].bytes, [expected]);
}

fn scroll_mid_row(owner: &Entity<Foundation>, visual: &mut VisualTestContext, row: f32) {
    owner.update(visual, |view, cx| {
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        view.scroll_editor(0., row * line, cx);
    });
}

#[gpui::test]
fn scrolled_text_does_not_show_above_the_sticky_rows(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll_mid_row(&owner, &mut visual, 8.5);
    paint(&mut visual);
    let clips = paint_clips(&mut visual);
    assert_nothing_above_the_stack(&clips, 1);
}

#[gpui::test]
fn split_panes_keep_scrolled_text_below_their_sticky_rows(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = opened(cx, &source());
    scroll_mid_row(&owner, &mut visual, 8.5);
    paint(&mut visual);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.split_editor_group(Axis::Horizontal, window, cx)
        })
    });
    paint(&mut visual);
    scroll_mid_row(&owner, &mut visual, 9.25);
    paint(&mut visual);
    let clips = paint_clips(&mut visual);
    assert_nothing_above_the_stack(&clips, 2);
}
