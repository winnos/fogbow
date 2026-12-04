use super::{TextSegment, fold_zoom, shape_code};
use crate::{
    state::{
        diagnostics::Diagnostic,
        editor::{LONG_LINE_BYTES, Viewport, expand_tabs_at, source_byte},
        folds::DisplayMap,
        inlay_hints::{Bias, Hint, Snapshot},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{App, Bounds, Pixels, Point, ShapedLine, TextAlign, TextRun, Window, fill, point, size};
use tempest_syntax::{Span, color::Literal};
use tempest_text::Buffer;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
pub(super) struct Pill {
    anchor: usize,
    bias: Bias,
    x: f32,
    left_gap: f32,
    right_gap: f32,
    content: Content,
}

#[derive(Clone)]
enum Content {
    Label { pad: f32, text: Box<ShapedLine> },
    Swatch { literal: Literal, size: f32 },
}

enum Inline<'a> {
    Hint(&'a Hint),
    Swatch(&'a Literal),
}

impl Inline<'_> {
    fn byte(&self) -> usize {
        match self {
            Self::Hint(hint) => hint.byte,
            Self::Swatch(literal) => literal.range.start,
        }
    }
}

impl Pill {
    pub(super) fn new(
        hint: &Hint,
        anchor: usize,
        x: f32,
        a: &ThemeAdapter,
        window: &Window,
        measure: bool,
    ) -> Self {
        let style = &a.scales.typography.code_sm;
        let metric = &a.scales.metric;
        let text = hint.label.replace(['\r', '\n', '\t'], " ");
        let len = text.len();
        #[cfg(test)]
        LABELS_SHAPED.with(|count| count.set(count.get() + 1));
        if measure {
            crate::state::measurement::count_inlay_label();
        }
        let label = window.text_system().shape_line(
            text.into(),
            length(style.size * fold_zoom(a)),
            &[TextRun {
                len,
                font: a.font(true, style, false),
                color: color(a.theme.color.editor_inlay_hint),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        Self {
            anchor,
            bias: hint.bias,
            x,
            left_gap: if hint.pad_left {
                metric.inlay_hint_gap
            } else {
                0.
            },
            right_gap: if hint.pad_right {
                metric.inlay_hint_gap
            } else {
                0.
            },
            content: Content::Label {
                pad: metric.inlay_hint_pad_x,
                text: Box::new(label),
            },
        }
    }

    fn swatch(literal: &Literal, anchor: usize, x: f32, a: &ThemeAdapter) -> Self {
        let metric = &a.scales.metric;
        Self {
            anchor,
            bias: Bias::Before,
            x,
            left_gap: 0.,
            right_gap: metric.color_swatch_gap * fold_zoom(a),
            content: Content::Swatch {
                literal: literal.clone(),
                size: (metric.color_swatch_size * fold_zoom(a))
                    .min(a.scales.typography.code_md.line),
            },
        }
    }

    fn fill_width(&self) -> f32 {
        match &self.content {
            Content::Label { pad, text } => f32::from(text.width()) + 2. * pad,
            Content::Swatch { size, .. } => *size,
        }
    }

    pub(super) fn right(&self) -> f32 {
        self.x + self.left_gap + self.fill_width() + self.right_gap
    }

    fn bounds(&self, origin: Point<Pixels>, line_height: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(
            origin
                + point(
                    length(self.x + self.left_gap),
                    length((line_height - height) / 2.),
                ),
            size(length(self.fill_width()), length(height)),
        )
    }
}

pub(super) struct Built {
    pub len: usize,
    pub parts: Vec<TextSegment>,
    pub pills: Vec<Pill>,
    pub width: f32,
}

pub(super) fn row(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    start: usize,
    limit: Option<usize>,
    spans: &[Span],
    diagnostics: &[Diagnostic],
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Built> {
    build_row(
        v,
        buffer,
        index,
        start,
        limit,
        spans,
        diagnostics,
        a,
        window,
        true,
    )
}

fn build_row(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    start: usize,
    limit: Option<usize>,
    spans: &[Span],
    diagnostics: &[Diagnostic],
    a: &ThemeAdapter,
    window: &Window,
    measure: bool,
) -> Option<Built> {
    if v.inlays.is_empty() {
        return None;
    }
    let line = buffer.line(index)?;
    if line.len_bytes() > LONG_LINE_BYTES {
        return None;
    }
    let len = line.len_bytes() - usize::from(index + 1 < buffer.line_count());
    let end = match limit {
        Some(0) => return None,
        Some(limit) => start + (limit - 1).min(len),
        None => start + len,
    };
    let hints = v.inlays.on_row(start..=end);
    let swatches = v.inlays.swatches(start..=end);
    if hints.is_empty() && swatches.is_empty() {
        return None;
    }

    let source = line.to_string();
    let source = source.trim_end_matches('\n');
    let mut hints = hints.iter().peekable();
    let mut swatches = swatches
        .iter()
        .filter(|literal| limit.is_none_or(|limit| literal.range.end <= start + limit))
        .peekable();
    let mut inlines = std::iter::from_fn(|| {
        if swatches.peek().is_none_or(|literal| {
            hints
                .peek()
                .is_some_and(|hint| hint.byte <= literal.range.start)
        }) {
            hints.next().map(Inline::Hint)
        } else {
            swatches.next().map(Inline::Swatch)
        }
    })
    .filter(|item| source.is_char_boundary(item.byte() - start))
    .peekable();
    inlines.peek()?;

    let mut parts = Vec::new();
    let mut pills = Vec::new();
    let mut cursor = 0;
    let mut column = 0;
    let mut x = 0.;
    // Keep the final text piece even when empty, so a hit past an end-of-row
    // pill still resolves to the source line end.
    loop {
        let last = inlines.peek().is_none();
        let anchor = inlines.peek().map_or(len, |item| item.byte() - start);
        let piece = &source[cursor..anchor];
        let (text, tabs) = expand_tabs_at(piece, column, v.tab_width);
        column += piece.chars().count() + tabs.last().map_or(0, |&(_, extra)| extra);
        let source_start = start + cursor;
        let first_span = spans.partition_point(|span| span.range.end <= source_start);
        let text = shape_code(
            text,
            source_start..start + anchor,
            &tabs,
            &spans[first_span..],
            diagnostics,
            a,
            window,
        );
        let width = f32::from(text.width());
        parts.push(TextSegment {
            source: cursor..anchor,
            x,
            text,
            tabs,
        });
        x += width;
        while let Some(item) = inlines.next_if(|item| item.byte() == start + anchor) {
            let pill = match item {
                Inline::Hint(hint) => Pill::new(hint, anchor, x, a, window, measure),
                Inline::Swatch(literal) => Pill::swatch(literal, anchor, x, a),
            };
            x = pill.right();
            pills.push(pill);
        }
        cursor = anchor;
        if last {
            break;
        }
    }

    Some(Built {
        len,
        parts,
        pills,
        width: x,
    })
}

pub(super) fn x_for_byte(parts: &[TextSegment], pills: &[Pill], byte: usize) -> f32 {
    let anchors = &pills[pills.partition_point(|pill| pill.anchor < byte)..];
    if let Some(first) = anchors.first().filter(|pill| pill.anchor == byte) {
        let after = anchors.partition_point(|pill| pill.anchor == byte && pill.bias == Bias::After);
        return anchors[..after].last().map_or(first.x, Pill::right);
    }
    let part = parts
        .partition_point(|part| part.source.end < byte)
        .min(parts.len() - 1);
    parts[part].x_for_byte(byte)
}

pub(super) fn sync_snapshot(v: &mut Viewport, snapshot: Snapshot) {
    if !v.inlays.is_empty() && snapshot.is_empty() {
        v.content_width = 0.;
    }
    v.inlays = snapshot;
}

fn geometry_row(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    start: usize,
    map: &DisplayMap,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<Built> {
    if v.inlays.is_empty() {
        return None;
    }
    // A fold starts at the visible header's delimiter, just before its first hidden row.
    let limit = (map.outer_header(index + 1) == Some(index))
        .then(|| buffer.line_to_byte(index + 1) - start - 1);
    // Caret reveal and hit-testing use the row geometry outside the display pass.
    build_row(v, buffer, index, start, limit, &[], &[], a, window, false)
}

pub(super) fn position_x(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    start: usize,
    byte: usize,
    map: &DisplayMap,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<f32> {
    let built = geometry_row(v, buffer, index, start, map, a, window)?;
    Some(x_for_byte(&built.parts, &built.pills, byte - start))
}

pub(super) fn hit_test_part(part: &TextSegment, x: f32) -> usize {
    let byte = part.hit_test(x);
    let end_x = part.x + f32::from(part.text.width());
    if byte != part.source.end || x >= end_x {
        return byte;
    }
    let Some((display, _)) = part.text.text.grapheme_indices(true).next_back() else {
        return byte;
    };
    // GPUI can return the piece end just past its final glyph's start.
    // Compare the two caret positions in row coordinates to avoid rounding
    // error from subtracting the piece's offset.
    let previous = part.source.start + source_byte(display, &part.tabs);
    if x - part.x_for_byte(previous) < end_x - x {
        previous
    } else {
        byte
    }
}

pub(super) fn hit_test(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    start: usize,
    x: f32,
    map: &DisplayMap,
    a: &ThemeAdapter,
    window: &Window,
) -> Option<usize> {
    let built = geometry_row(v, buffer, index, start, map, a, window)?;
    let part = built
        .parts
        .iter()
        .find(|part| x <= part.x + f32::from(part.text.width()))
        .or_else(|| built.parts.last())?;
    Some(hit_test_part(part, x))
}

/// Hit-test in text-row coordinates, after resolving the row and subtracting the
/// editor's text origin. The returned bounds use the same coordinate space.
pub(super) fn swatch_at(
    v: &Viewport,
    buffer: &Buffer,
    index: usize,
    position: Point<Pixels>,
    map: &DisplayMap,
    a: &ThemeAdapter,
    window: &Window,
    mode: crate::state::view_mode::ViewMode,
) -> Option<(Literal, Bounds<Pixels>)> {
    if v.wrap.is_some() {
        return None;
    }
    let a = a.for_view_mode(mode);
    let start = buffer.line_to_byte(index);
    let line_height = a.scales.typography.code_md.line;
    let built = geometry_row(v, buffer, index, start, map, a, window)?;
    built.pills.iter().find_map(|pill| {
        let Content::Swatch { literal, size } = &pill.content else {
            return None;
        };
        let bounds = pill.bounds(point(length(0.), length(0.)), line_height, *size);
        bounds
            .contains(&position)
            .then(|| (literal.clone(), bounds))
    })
}

pub(super) fn paint(
    pills: &[Pill],
    origin: Point<Pixels>,
    line_height: f32,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &mut App,
) {
    for pill in pills {
        match &pill.content {
            Content::Label { pad, text } => {
                let origin = origin + point(length(pill.x + pill.left_gap), length(0.));
                paint_label_pill(text, origin, line_height, length(*pad), a, window, cx)
                    .expect("inlay hint glyph paint");
            }
            Content::Swatch { literal, size } => {
                let bounds = pill.bounds(origin, line_height, *size);
                crate::color_swatches::paint(bounds, literal.rgba, a, window);
            }
        }
    }
}

pub(super) fn paint_label_pill(
    label: &ShapedLine,
    origin: Point<Pixels>,
    line_height: f32,
    pad: Pixels,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Result<Point<Pixels>> {
    let height = (a.scales.typography.code_sm.line * fold_zoom(a)).min(line_height);
    let bounds = Bounds::new(
        origin + point(length(0.), length((line_height - height) / 2.)),
        size(label.width + pad * 2., length(height)),
    );
    let radius = length(a.scales.radius.full).min(bounds.size.width.min(bounds.size.height) / 2.);
    let background = color(a.theme.color.editor_inlay_hint_background);
    window.paint_quad(fill(bounds, background).corner_radii(radius));
    let text_origin = bounds.origin + point(pad, length(0.));
    label.paint(
        text_origin,
        length(height),
        TextAlign::Left,
        None,
        window,
        cx,
    )?;
    Ok(text_origin)
}

#[cfg(test)]
thread_local! {
    static LABELS_SHAPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::{LABELS_SHAPED, row};
    use crate::{
        editor::{Row, SHAPED_TEXT, display_tests::fold},
        foundation::Foundation,
        input::tests::{setup, state},
        state::{
            editor::{LONG_LINE_BYTES, Viewport, expand_tabs},
            lsp::InlayHint,
            theme::{Appearance, Color, Colors},
        },
        theme_adapter::{ThemeAdapter, color},
    };
    use gpui::{
        Bounds, Entity, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, Pixels, Point,
        Quad, ScaledPixels, TestAppContext, VisualTestContext, point,
    };
    use std::ops::Range;
    use tempest_lsp::inlay_hints::Kind;
    use tempest_text::{Buffer, Selection, SelectionSet};

    fn hint(byte: usize, kind: Kind, label: &str) -> InlayHint {
        InlayHint {
            byte,
            label: label.into(),
            kind,
            padding_left: true,
            padding_right: true,
        }
    }

    fn set_hints(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        hints: impl IntoIterator<Item = InlayHint>,
    ) {
        let hints = hints.into_iter().collect();
        owner.update(visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let len = doc.buffer.as_ref().unwrap().len_bytes();
            doc.inlay_hints.replace(0..len, hints);
            cx.notify();
        });
    }

    fn select(owner: &Entity<Foundation>, visual: &mut VisualTestContext, selection: Selection) {
        owner.update(visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.selections = SelectionSet {
                selections: vec![selection],
            };
            view.reset_caret(cx);
            cx.notify();
        });
    }

    fn draw(visual: &mut VisualTestContext) {
        SHAPED_TEXT.with(|calls| calls.borrow_mut().clear());
        LABELS_SHAPED.with(|count| count.set(0));
        visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
    }

    fn quad_for(visual: &mut VisualTestContext, token: fn(&Colors) -> Color) -> Quad {
        visual.update(|window, app| {
            let ink = color(token(&app.global::<ThemeAdapter>().theme.color));
            let mut matching = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.background == ink.into());
            let quad = matching.next().expect("expected editor quad");
            assert!(matching.next().is_none(), "expected one editor quad");
            quad
        })
    }

    fn pill(visual: &mut VisualTestContext) -> Quad {
        quad_for(visual, |c| c.editor_inlay_hint_background)
    }

    fn caret(visual: &mut VisualTestContext) -> Quad {
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let ink = color(a.theme.color.editor_caret);
            let scale = window.scale_factor();
            let mut matching = window.painted_quads().into_iter().filter(|quad| {
                quad.background == ink.into()
                    && quad.bounds.size.height == (a.scales.typography.code_md.line * scale).into()
                    && quad.bounds.size.width == (a.scales.border.indicator * scale).into()
            });
            let quad = matching.next().expect("expected editor caret");
            assert!(matching.next().is_none(), "expected one editor caret");
            quad
        })
    }

    fn content_width(owner: &Entity<Foundation>, visual: &VisualTestContext) -> f32 {
        owner.read_with(visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .content_width
        })
    }

    #[gpui::test]
    fn a_row_without_hints_is_shaped_exactly_as_before(cx: &mut TestAppContext) {
        let text = "quả\tx\n".repeat(160);
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        draw(&mut visual);
        let before = SHAPED_TEXT.with(|calls| calls.borrow().clone());
        assert!(!before.is_empty());
        set_hints(
            &owner,
            &mut visual,
            [hint(text.len() - 2, Kind::Type, ": number")],
        );
        draw(&mut visual);
        SHAPED_TEXT.with(|calls| assert_eq!(*calls.borrow(), before));
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 0));
    }

    #[gpui::test]
    fn a_hint_takes_room_between_the_text_pieces(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(500)");
        select(&owner, &mut visual, Selection::caret(4));
        draw(&mut visual);
        let plain = caret(&mut visual);
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "timeout:")]);
        draw(&mut visual);
        let hint = pill(&mut visual);
        let shifted = caret(&mut visual);
        assert!(shifted.bounds.origin.x - plain.bounds.origin.x > hint.bounds.size.width);
        assert!(hint.bounds.origin.x > plain.bounds.origin.x - length_of_cell(&mut visual));
        assert!(hint.bounds.right() < shifted.bounds.origin.x);
    }

    fn length_of_cell(visual: &mut VisualTestContext) -> gpui::ScaledPixels {
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let digit =
                crate::editor::shape("0".into(), color(a.theme.color.text_primary), a, window);
            (digit.width().as_f32() * window.scale_factor()).into()
        })
    }

    #[gpui::test]
    fn the_caret_at_a_parameter_hint_is_painted_after_the_label(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(500)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "timeout:")]);
        select(&owner, &mut visual, Selection::caret(3));
        draw(&mut visual);
        assert!(caret(&mut visual).bounds.origin.x > pill(&mut visual).bounds.right());
    }

    #[gpui::test]
    fn the_caret_at_a_type_hint_is_painted_before_the_label(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"let n = 500;");
        set_hints(&owner, &mut visual, [hint(5, Kind::Type, ": number")]);
        select(&owner, &mut visual, Selection::caret(5));
        draw(&mut visual);
        assert!(caret(&mut visual).bounds.origin.x < pill(&mut visual).bounds.origin.x);
    }

    #[gpui::test]
    fn after_and_before_hints_at_one_anchor_surround_the_caret(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"abc");
        set_hints(
            &owner,
            &mut visual,
            [
                hint(1, Kind::Type, ": number"),
                hint(1, Kind::Parameter, "n:"),
            ],
        );
        select(&owner, &mut visual, Selection::caret(1));
        draw(&mut visual);
        let caret_x = caret(&mut visual).bounds.origin.x;
        let pills: Vec<_> = visual.update(|window, app| {
            let ink = color(
                app.global::<ThemeAdapter>()
                    .theme
                    .color
                    .editor_inlay_hint_background,
            );
            window
                .painted_quads()
                .into_iter()
                .filter(|q| q.background == ink.into())
                .collect()
        });
        assert_eq!(pills.len(), 2);
        assert!(pills[0].bounds.right() < caret_x);
        assert!(caret_x < pills[1].bounds.origin.x);
        assert!(pills[0].bounds.size.width < pills[1].bounds.size.width);
    }

    #[gpui::test]
    fn a_selection_across_a_hint_extends_to_the_text_on_both_sides(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(500)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "timeout:")]);
        select(&owner, &mut visual, Selection { anchor: 2, head: 5 });
        draw(&mut visual);
        let selected = quad_for(&mut visual, |c| c.editor_selection);
        let pill = pill(&mut visual);
        assert!(selected.bounds.origin.x < pill.bounds.origin.x);
        assert!(selected.bounds.right() > pill.bounds.right());
        assert!(selected.order < pill.order);
    }

    #[gpui::test]
    fn a_click_on_a_pill_puts_the_caret_at_the_anchor(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"abc");
        for (anchor, kind) in [(0, Kind::Parameter), (1, Kind::Type), (3, Kind::Other)] {
            select(
                &owner,
                &mut visual,
                Selection::caret(if anchor == 0 { 3 } else { 0 }),
            );
            set_hints(&owner, &mut visual, [hint(anchor, kind, "label")]);
            draw(&mut visual);
            let center = pill(&mut visual).bounds.center();
            let scale = visual.update(|window, _| window.scale_factor());
            visual.simulate_click(
                point(
                    crate::theme_adapter::length(center.x.as_f32() / scale),
                    crate::theme_adapter::length(center.y.as_f32() / scale),
                ),
                Modifiers::default(),
            );
            assert_eq!(state(&owner, &visual).1, Selection::caret(anchor));
        }
    }

    fn hinted_row(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        source: &str,
        tab_width: usize,
    ) -> Row {
        let inlays = owner.read_with(visual, |view, _| {
            view.inlay_snapshot(view.documents.active().unwrap(), None)
        });
        visual.update(|window, app| {
            let buffer = Buffer::new(source);
            let v = Viewport {
                inlays,
                tab_width,
                ..Default::default()
            };
            let built = row(
                &v,
                &buffer,
                0,
                0,
                None,
                &[],
                &[],
                app.global::<ThemeAdapter>(),
                window,
            )
            .unwrap();
            Row {
                diagnostics: Vec::new(),
                index: 0,
                start: 0,
                len: built.len,
                number: built.parts[0].text.clone(),
                parts: built.parts,
                inlays: built.pills,
            }
        })
    }

    #[gpui::test]
    fn hit_test_and_caret_position_agree_on_every_byte_of_a_hinted_row(cx: &mut TestAppContext) {
        let source = "a\tquả\tđỏ";
        let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
        set_hints(
            &owner,
            &mut visual,
            [
                hint(1, Kind::Parameter, "a:"),
                hint(4, Kind::Parameter, "b:"),
                hint(4, Kind::Type, ": T"),
                hint(source.len(), Kind::Other, " = 0"),
            ],
        );
        let row = hinted_row(&owner, &mut visual, source, 4);
        for index in source
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([source.len()])
        {
            let x = row.x_for_byte(index);
            assert_eq!(row.hit_test(x), index, "source byte {index}");
        }
        let last = source.char_indices().next_back().unwrap().0;
        let left = row.x_for_byte(last);
        let advance = row.x_for_byte(source.len()) - left;
        assert_eq!(row.hit_test(left + advance * 0.25), last);
        assert_eq!(row.hit_test(left + advance * 0.75), source.len());
    }

    #[gpui::test]
    fn tab_stops_after_a_hint_stay_source_based(cx: &mut TestAppContext) {
        let source = "a\tquả\tđỏ\tx";
        let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
        set_hints(
            &owner,
            &mut visual,
            [
                hint(1, Kind::Parameter, "name:"),
                hint(4, Kind::Type, ": T"),
                hint(7, Kind::Parameter, "colour:"),
            ],
        );
        let row = hinted_row(&owner, &mut visual, source, 4);
        let display: String = row
            .parts
            .iter()
            .map(|part| part.text.text.as_ref())
            .collect();
        assert_eq!(display, expand_tabs(source, 4).0);
    }

    #[gpui::test]
    fn content_width_includes_the_pills(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, &[b'x'; 200]);
        draw(&mut visual);
        let plain = content_width(&owner, &visual);
        set_hints(&owner, &mut visual, [hint(1, Kind::Type, ": number")]);
        draw(&mut visual);
        let hint_width = visual.update(|window, _| window.scale_factor());
        let pill_width = pill(&mut visual).bounds.size.width.as_f32() / hint_width;
        assert!(content_width(&owner, &visual) > plain + pill_width);
        set_hints(&owner, &mut visual, []);
        draw(&mut visual);
        assert_eq!(content_width(&owner, &visual), plain);
    }

    #[gpui::test]
    fn rows_over_the_long_line_limit_shape_no_labels(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, &vec![b'x'; LONG_LINE_BYTES + 1]);
        set_hints(&owner, &mut visual, [hint(1, Kind::Type, ": string")]);
        draw(&mut visual);
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 0));
    }

    #[gpui::test]
    fn a_folded_header_lays_out_no_hint_at_or_after_the_fold(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"header\nbody\nbelow");
        owner.update(&mut visual, |view, cx| {
            fold(
                view.documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap(),
                0,
                1,
            );
            cx.notify();
        });
        draw(&mut visual);
        let before = quad_for(&mut visual, |c| c.editor_fold_placeholder);
        set_hints(
            &owner,
            &mut visual,
            [hint(6, Kind::Type, ": T"), hint(8, Kind::Parameter, "x:")],
        );
        draw(&mut visual);
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 0));
        let with_hidden_hints = quad_for(&mut visual, |c| c.editor_fold_placeholder);
        assert_eq!(with_hidden_hints.bounds, before.bounds);
        set_hints(&owner, &mut visual, [hint(3, Kind::Type, ": T")]);
        draw(&mut visual);
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 1));
        assert!(
            quad_for(&mut visual, |c| c.editor_fold_placeholder)
                .bounds
                .origin
                .x
                > pill(&mut visual).bounds.right()
        );
    }

    #[gpui::test]
    fn only_hints_on_visible_rows_are_shaped(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, "x\n".repeat(2_000).as_bytes());
        let hints = (0..2_000).map(|row| hint(row * 2 + 1, Kind::Type, ": T"));
        set_hints(&owner, &mut visual, hints);
        draw(&mut visual);
        let visible = owner.read_with(&visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .visible
                .len()
        });
        assert!((1..2_000).contains(&visible));
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), visible));
    }

    #[gpui::test]
    fn pills_use_the_inlay_tokens_in_both_themes(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"abc");
        set_hints(&owner, &mut visual, [hint(1, Kind::Type, ": string")]);
        for appearance in [Appearance::Dark, Appearance::Light] {
            visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
            draw(&mut visual);
            let pill = pill(&mut visual);
            visual.update(|window, app| {
                let scales = &app.global::<ThemeAdapter>().scales;
                let scale = window.scale_factor();
                assert_eq!(
                    pill.bounds.size.height,
                    (scales.typography.code_sm.line * scale).into()
                );
                let radius = (scales.radius.full * scale).min(
                    pill.bounds
                        .size
                        .width
                        .as_f32()
                        .min(pill.bounds.size.height.as_f32())
                        / 2.,
                );
                assert_eq!(pill.corner_radii.top_left, radius.into());
            });
        }
    }

    fn input_bounds(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        range: Range<usize>,
    ) -> Bounds<Pixels> {
        visual.update(|window, app| {
            let view = owner.read(app);
            view.input_range_bounds(range, view.input.bounds.unwrap().1, window, app)
                .unwrap()
        })
    }

    #[gpui::test]
    fn input_bounds_at_a_hinted_caret_match_the_painted_caret(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(500)");
        select(&owner, &mut visual, Selection::caret(3));
        draw(&mut visual);
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "timeout:")]);
        let bounds = input_bounds(&owner, &mut visual, 3..3);
        draw(&mut visual);
        let painted = caret(&mut visual).bounds;
        visual.update(|window, _| {
            let bounds = window
                .pixel_snap_bounds(bounds)
                .scale(window.scale_factor());
            assert_eq!(bounds.origin, painted.origin);
            assert_eq!(bounds.size.height, painted.size.height);
        });
    }

    #[gpui::test]
    fn revealing_a_caret_right_of_hints_scrolls_far_enough(cx: &mut TestAppContext) {
        let text = "x".repeat(200);
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        set_hints(
            &owner,
            &mut visual,
            [hint(1, Kind::Parameter, "an_extended_parameter_name:")],
        );
        draw(&mut visual);
        visual.simulate_keystrokes("end");
        draw(&mut visual);
        assert_eq!(state(&owner, &visual).1, Selection::caret(text.len()));
        let painted = caret(&mut visual).bounds;
        visual.update(|window, app| {
            let view = owner.read(app);
            assert!(view.documents.active().unwrap().viewport.borrow().x > 0.);
            let area = view.input.bounds.unwrap().1.scale(window.scale_factor());
            assert!(
                area.intersect(&painted) == painted,
                "caret falls outside {area:?}: {painted:?}"
            );
        });
    }

    #[gpui::test]
    fn a_fold_header_text_end_ignores_hints_at_the_fold(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"header\nbody\nbelow");
        owner.update(&mut visual, |view, cx| {
            fold(view.documents.get_mut(1).unwrap(), 0, 1);
            cx.notify();
        });
        set_hints(
            &owner,
            &mut visual,
            [
                hint(3, Kind::Type, ": T"),
                hint(6, Kind::Parameter, "hidden:"),
            ],
        );
        draw(&mut visual);
        let placeholder = quad_for(&mut visual, |c| c.editor_fold_placeholder).bounds;
        let text_end = input_bounds(&owner, &mut visual, 6..6).origin.x;
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let gap = a.scales.metric.fold_placeholder_gap * super::fold_zoom(a);
            let x = (f32::from(text_end) + gap) * window.scale_factor();
            assert!((x - placeholder.origin.x.as_f32()).abs() <= 0.5);
            let scale = window.scale_factor();
            let at = placeholder
                .center()
                .map(|axis| (axis.as_f32() / scale).into());
            assert_eq!(
                owner.read(app).editor_hit_at(at, window, app),
                Some((6, true))
            );
        });
    }

    fn point_index(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        at: Point<ScaledPixels>,
    ) -> usize {
        visual.update(|window, app| {
            let at = at.map(|axis| (axis.as_f32() / window.scale_factor()).into());
            owner.update(app, |view, cx| {
                view.character_index_for_point(at, window, cx).unwrap()
            })
        })
    }

    #[gpui::test]
    fn index_at_a_point_on_a_pill_is_the_anchor(cx: &mut TestAppContext) {
        let text = "😀abc";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        for (byte, kind) in [(0, Kind::Parameter), (5, Kind::Type), (7, Kind::Other)] {
            set_hints(&owner, &mut visual, [hint(byte, kind, "name:")]);
            draw(&mut visual);
            let center = pill(&mut visual).bounds.center();
            let index = point_index(&owner, &mut visual, center);
            assert_eq!(
                index,
                text[..byte].encode_utf16().count(),
                "source byte {byte}"
            );
        }
    }

    #[gpui::test]
    fn index_at_point_round_trips_on_a_hinted_row(cx: &mut TestAppContext) {
        let text = "😀\tquả\tđỏ";
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        set_hints(
            &owner,
            &mut visual,
            [
                hint(4, Kind::Parameter, "name:"),
                hint(5, Kind::Type, ": T"),
            ],
        );
        for byte in text
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([text.len()])
        {
            select(&owner, &mut visual, Selection::caret(byte));
            draw(&mut visual);
            let caret = caret(&mut visual).bounds;
            let index = point_index(&owner, &mut visual, point(caret.origin.x, caret.center().y));
            assert_eq!(
                index,
                text[..byte].encode_utf16().count(),
                "source byte {byte}"
            );
        }
    }

    #[gpui::test]
    fn vertical_moves_keep_the_source_column_across_hinted_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"abcde\nx\nabcde");
        set_hints(
            &owner,
            &mut visual,
            [
                hint(1, Kind::Parameter, "first:"),
                hint(6, Kind::Type, ": T"),
                hint(9, Kind::Parameter, "last:"),
            ],
        );
        select(&owner, &mut visual, Selection::caret(4));
        draw(&mut visual);
        for (key, byte) in [("down", 7), ("down", 12), ("up", 7), ("up", 4)] {
            visual.simulate_keystrokes(key);
            assert_eq!(state(&owner, &visual).1, Selection::caret(byte));
        }
    }

    const TELEX: &str = "tiế";

    fn mark_telex(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, TELEX, None, window, cx);
                assert_eq!(view.marked_text_range(window, cx), Some(3..6));
            });
        });
        draw(visual);
    }

    fn unmark(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
        visual.update(|window, app| {
            owner.update(app, |view, cx| view.unmark_text(window, cx));
        });
        draw(visual);
    }

    #[gpui::test]
    fn a_hint_before_the_composition_does_not_move(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(x)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "name:")]);
        select(&owner, &mut visual, Selection::caret(3));
        draw(&mut visual);
        let before = pill(&mut visual).bounds;
        mark_telex(&owner, &mut visual);
        assert_eq!(pill(&mut visual).bounds, before);
        assert_eq!(state(&owner, &visual).0, "fn(x)");
        unmark(&owner, &mut visual);
        assert_eq!(pill(&mut visual).bounds, before);
        assert_eq!(state(&owner, &visual).0, "fn(tiếx)");
    }

    #[gpui::test]
    fn a_type_hint_at_the_composition_stays_until_commit(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(x)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Type, ": T")]);
        select(&owner, &mut visual, Selection::caret(3));
        draw(&mut visual);
        let before = pill(&mut visual).bounds;
        mark_telex(&owner, &mut visual);
        let preview = pill(&mut visual).bounds;
        assert_eq!(preview, before);
        assert!(preview.origin.x < caret(&mut visual).bounds.origin.x);
        let center = preview.center();
        let index = point_index(&owner, &mut visual, center);
        assert_eq!(index, 3, "pill stays attached to the preview anchor");
        assert_eq!(state(&owner, &visual).0, "fn(x)");
        unmark(&owner, &mut visual);
        assert!(pill(&mut visual).bounds.origin.x > preview.origin.x);
        assert_eq!(state(&owner, &visual).0, "fn(tiếx)");
    }

    #[gpui::test]
    fn a_hint_after_the_composition_moves_with_its_anchor(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(x)");
        set_hints(&owner, &mut visual, [hint(4, Kind::Type, ": T")]);
        select(&owner, &mut visual, Selection::caret(3));
        draw(&mut visual);
        let before = pill(&mut visual).bounds;
        mark_telex(&owner, &mut visual);
        let preview = pill(&mut visual).bounds;
        assert!(preview.origin.x > before.origin.x);
        assert!(preview.origin.x > caret(&mut visual).bounds.origin.x);
        let center = preview.center();
        let index = point_index(&owner, &mut visual, center);
        assert_eq!(index, 7, "pill stays attached to the preview anchor");
        assert_eq!(state(&owner, &visual).0, "fn(x)");
        unmark(&owner, &mut visual);
        assert_eq!(pill(&mut visual).bounds, preview);
        assert_eq!(state(&owner, &visual).0, "fn(tiếx)");
    }

    #[gpui::test]
    fn a_hint_inside_the_marked_replacement_paints_at_its_start(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(500)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "timeout:")]);
        select(&owner, &mut visual, Selection { anchor: 2, head: 6 });
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, TELEX, None, window, cx);
                assert_eq!(view.marked_text_range(window, cx), Some(2..5));
            });
        });
        draw(&mut visual);
        let center = pill(&mut visual).bounds.center();
        let index = point_index(&owner, &mut visual, center);
        assert_eq!(index, 2);
        assert_eq!(state(&owner, &visual).0, "fn(500)");
        unmark(&owner, &mut visual);
        assert_eq!(state(&owner, &visual).0, "fntiế)");
    }

    #[gpui::test]
    fn the_marked_underline_starts_after_an_after_bias_pill(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(x)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "name:")]);
        select(&owner, &mut visual, Selection::caret(3));
        mark_telex(&owner, &mut visual);
        let pill = pill(&mut visual).bounds;
        let marked = input_bounds(&owner, &mut visual, 3..6);
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let hairline = crate::theme_adapter::length(a.scales.border.hairline);
            let bounds = Bounds::new(
                point(marked.origin.x, marked.bottom() - hairline),
                gpui::size(marked.size.width, hairline),
            );
            let expected = Bounds::from_corners(
                window.pixel_snap_point(bounds.origin),
                window.pixel_snap_point(bounds.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(expected.origin.x > pill.right());
            let underlines: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.background == color(a.theme.color.text_primary).into())
                .map(|quad| quad.bounds)
                .collect();
            assert!(
                underlines.contains(&expected),
                "expected {expected:?}, painted {underlines:?}"
            );
        });
    }

    #[gpui::test]
    fn enter_escape_and_tab_next_to_a_hint_act_on_the_composition_only(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"fn(x)");
        set_hints(&owner, &mut visual, [hint(3, Kind::Parameter, "name:")]);
        select(&owner, &mut visual, Selection::caret(3));
        mark_telex(&owner, &mut visual);
        let before = pill(&mut visual).bounds;
        for key in ["enter", "escape", "tab"] {
            // The platform IME handles the mark through its callbacks. Send the raw key
            // without GPUI's test-only synthetic newline and tab input.
            visual.simulate_event(KeyDownEvent {
                keystroke: Keystroke {
                    key: key.into(),
                    key_char: None,
                    modifiers: Modifiers::default(),
                },
                is_held: false,
                prefer_character_input: false,
            });
            assert_eq!(
                state(&owner, &visual),
                ("fn(x)".into(), Selection::caret(3)),
                "{key}"
            );
            owner.read_with(&visual, |view, _| {
                assert!(view.editor_focused(), "{key} moved focus");
                assert_eq!(
                    view.visible_snapshot().unwrap().0.serialize(),
                    "fn(tiếx)",
                    "{key}"
                );
            });
            draw(&mut visual);
            assert_eq!(pill(&mut visual).bounds, before, "{key}");
        }
    }

    fn carets(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<Selection> {
        owner.read_with(visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .selections
                .selections
                .clone()
        })
    }

    fn anchors(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<usize> {
        owner.read_with(visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .inlay_hints
                .snapshot()
                .on_row(0..=usize::MAX)
                .iter()
                .map(|hint| hint.byte)
                .collect()
        })
    }

    fn quads(visual: &mut VisualTestContext, caret_ink: bool) -> Vec<Quad> {
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            let mut quads: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    if caret_ink {
                        (quad.background == color(a.theme.color.editor_caret).into()
                            || quad.background
                                == color(a.theme.color.editor_caret_secondary).into())
                            && quad.bounds.size.width == (a.scales.border.indicator * scale).into()
                    } else {
                        quad.background == color(a.theme.color.editor_inlay_hint_background).into()
                    }
                })
                .collect();
            quads.sort_by(|a, b| {
                (a.bounds.origin.y, a.bounds.origin.x)
                    .partial_cmp(&(b.bounds.origin.y, b.bounds.origin.x))
                    .unwrap()
            });
            quads
        })
    }

    #[gpui::test]
    fn two_carets_type_and_move_next_to_their_own_parameter_hints(cx: &mut TestAppContext) {
        let source = "f(1, 2)\nf(3, 4)";
        let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
        set_hints(
            &owner,
            &mut visual,
            [
                hint(2, Kind::Parameter, "a:"),
                hint(5, Kind::Parameter, "b:"),
                hint(10, Kind::Parameter, "a:"),
                hint(13, Kind::Parameter, "b:"),
            ],
        );
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.selections = SelectionSet {
                selections: vec![Selection::caret(2), Selection::caret(10)],
            };
            view.reset_caret(cx);
            cx.notify();
        });
        draw(&mut visual);
        visual.simulate_input("x");
        draw(&mut visual);
        assert_eq!(state(&owner, &visual).0, "f(x1, 2)\nf(x3, 4)");
        assert_eq!(
            carets(&owner, &visual),
            [Selection::caret(3), Selection::caret(12)]
        );
        assert_eq!(anchors(&owner, &visual), [2, 6, 11, 15]);

        visual.simulate_keystrokes("left");
        draw(&mut visual);
        assert_eq!(
            carets(&owner, &visual),
            [Selection::caret(2), Selection::caret(11)]
        );
        let carets_painted = quads(&mut visual, true);
        let pills = quads(&mut visual, false);
        assert_eq!(carets_painted.len(), 2);
        assert_eq!(pills.len(), 4);
        assert_eq!(
            carets_painted[0].bounds.origin.x,
            carets_painted[1].bounds.origin.x
        );
        for (row, caret) in carets_painted.iter().enumerate() {
            assert!(caret.bounds.origin.x > pills[row * 2].bounds.right());
            assert!(caret.bounds.origin.x < pills[row * 2 + 1].bounds.origin.x);
        }

        visual.simulate_keystrokes("left");
        assert_eq!(
            carets(&owner, &visual),
            [Selection::caret(1), Selection::caret(10)]
        );
        visual.simulate_keystrokes("cmd-z");
        draw(&mut visual);
        assert_eq!(state(&owner, &visual).0, source);
        assert_eq!(anchors(&owner, &visual), [2, 5, 10, 13]);
    }

    #[gpui::test]
    fn hints_inside_a_fold_are_laid_out_again_after_unfolding(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, b"header\nbody\nbelow");
        owner.update(&mut visual, |view, cx| {
            fold(
                view.documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap(),
                0,
                1,
            );
            cx.notify();
        });
        set_hints(&owner, &mut visual, [hint(8, Kind::Parameter, "x:")]);
        select(&owner, &mut visual, Selection::caret(0));
        draw(&mut visual);
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 0));
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.editor_command(crate::state::actions::ActionId::Unfold, window, cx)
            })
        });
        draw(&mut visual);
        owner.read_with(&visual, |view, _| {
            assert!(view.documents.active().unwrap().folds.is_empty())
        });
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 1));
        assert_eq!(anchors(&owner, &visual), [8]);
        select(&owner, &mut visual, Selection::caret(8));
        draw(&mut visual);
        assert!(caret(&mut visual).bounds.origin.x > pill(&mut visual).bounds.right());
    }

    fn set_swatches(doc: &mut crate::state::documents::Document) {
        use crate::state::color_swatches::Swatches;
        use tempest_syntax::{SyntaxState, language_for_path};

        let buffer = doc.buffer.as_ref().unwrap();
        let language = language_for_path(&doc.path).unwrap();
        let syntax = SyntaxState::new(language, buffer).unwrap();
        doc.syntax.swatches.snapshot = Swatches::scan(
            &syntax.snapshot(),
            buffer,
            language.id,
            &[0..buffer.len_bytes()],
        );
    }

    fn swatch_bounds(visual: &mut VisualTestContext) -> Vec<Bounds<gpui::ScaledPixels>> {
        visual.update(|window, app| {
            crate::color_swatches::painted_bounds(window, app.global::<ThemeAdapter>())
        })
    }

    #[gpui::test]
    fn swatch_at_returns_only_the_square_and_keeps_caret_geometry(cx: &mut TestAppContext) {
        let source = "const tiêng =\t'#369';";
        let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
        let anchor = source.find('#').unwrap();
        owner.update(&mut visual, |view, cx| {
            set_swatches(
                view.documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap(),
            );
            cx.notify();
        });
        set_hints(
            &owner,
            &mut visual,
            [
                hint(anchor, tempest_lsp::inlay_hints::Kind::Parameter, "value:"),
                hint(anchor, tempest_lsp::inlay_hints::Kind::Type, ": string"),
            ],
        );
        let built = hinted_row(&owner, &mut visual, source, 4);
        for byte in source
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([source.len()])
        {
            assert_eq!(built.hit_test(built.x_for_byte(byte)), byte);
        }
        let [after, before, swatch] = &built.inlays[..] else {
            panic!("two hints and a swatch")
        };
        assert_eq!(built.x_for_byte(anchor), after.right());
        assert_eq!(before.right(), swatch.x);
        let inlays = owner.read_with(&visual, |view, _| {
            view.inlay_snapshot(view.documents.active().unwrap(), None)
        });
        visual.update(|window, app| {
            use super::{DisplayMap, length, swatch_at};
            let a = app.global::<ThemeAdapter>();
            let line = a.scales.typography.code_md.line;
            let viewport = Viewport {
                inlays,
                tab_width: 4,
                ..Default::default()
            };
            let buffer = Buffer::new(source);
            let map = DisplayMap::default();
            let hit = |p| {
                swatch_at(
                    &viewport,
                    &buffer,
                    0,
                    p,
                    &map,
                    a,
                    window,
                    Default::default(),
                )
            };
            let origin = point(length(0.), length(0.));
            let square = swatch.bounds(origin, line, swatch.fill_width());
            let (literal, bounds) = hit(square.center()).unwrap();
            assert_eq!(literal.range, anchor..anchor + 4);
            assert_eq!(bounds, square);
            assert!(hit(square.origin).is_some());
            assert!(
                hit(point(square.right(), square.center().y)).is_none(),
                "right gap"
            );
            assert!(
                hit(point(square.center().x, square.bottom())).is_none(),
                "line below the square"
            );
            assert!(
                hit(before.bounds(origin, line, swatch.fill_width()).center()).is_none(),
                "hint"
            );
        });
    }

    #[gpui::test]
    fn marked_text_moves_the_swatch_and_preserves_ime_hit_testing(cx: &mut TestAppContext) {
        let source = "const x = '#3698';";
        let (_temp, owner, mut visual) = setup(cx, source.as_bytes());
        owner.update(&mut visual, |view, cx| {
            set_swatches(
                view.documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap(),
            );
            cx.notify();
        });
        let anchor = source.find('#').unwrap();
        select(&owner, &mut visual, Selection::caret(6));
        draw(&mut visual);
        let before = swatch_bounds(&mut visual)[0];
        assert_eq!(point_index(&owner, &mut visual, before.center()), anchor);
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, "tiế😀", None, window, cx);
            });
        });
        draw(&mut visual);
        let after = swatch_bounds(&mut visual)[0];
        assert!(after.origin.x > before.origin.x);
        assert_eq!(point_index(&owner, &mut visual, after.center()), anchor + 5);
    }

    #[gpui::test]
    fn swatches_obey_wrap_long_line_and_fold_limits(cx: &mut TestAppContext) {
        let text = format!(
            "const a = '#abc'; const b = `RGB(1\n 2 3)`; const hidden = '#f00';\nconst long = '#fed';{}\nconst c = '#123';",
            " ".repeat(LONG_LINE_BYTES)
        );
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| {
            set_swatches(
                view.documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap(),
            );
            cx.notify();
        });
        draw(&mut visual);
        assert_eq!(
            swatch_bounds(&mut visual).len(),
            4,
            "over-long row is skipped"
        );
        owner.update(&mut visual, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            fold(doc, 0, 1);
            cx.notify();
        });
        draw(&mut visual);
        assert_eq!(
            swatch_bounds(&mut visual).len(),
            2,
            "the header swatch renders and both literals touching the hidden row are skipped"
        );
        owner.update(&mut visual, |view, cx| {
            view.settings.soft_wrap = true;
            cx.notify();
        });
        draw(&mut visual);
        assert!(owner.read_with(&visual, |view, _| {
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .wrap
                .is_some()
        }));
        assert!(swatch_bounds(&mut visual).is_empty(), "soft wrap is active");
    }
}
