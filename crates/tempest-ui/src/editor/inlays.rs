use super::{TextSegment, fold_zoom, shape_code};
use crate::{
    state::{
        diagnostics::Diagnostic,
        editor::{LONG_LINE_BYTES, Viewport, expand_tabs_at, source_byte},
        inlay_hints::{Bias, Hint},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{ShapedLine, TextRun, Window};
use tempest_syntax::Span;
use tempest_text::Buffer;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
pub(super) struct Pill {
    anchor: usize,
    bias: Bias,
    x: f32,
    left_gap: f32,
    right_gap: f32,
    pad: f32,
    label: ShapedLine,
}

impl Pill {
    fn new(hint: &Hint, anchor: usize, x: f32, a: &ThemeAdapter, window: &Window) -> Self {
        let style = &a.scales.typography.code_sm;
        let metric = &a.scales.metric;
        let text = hint.label.replace(['\r', '\n', '\t'], " ");
        let len = text.len();
        #[cfg(test)]
        LABELS_SHAPED.with(|count| count.set(count.get() + 1));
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
            pad: metric.inlay_hint_pad_x,
            label,
        }
    }

    fn fill_width(&self) -> f32 {
        f32::from(self.label.width()) + 2. * self.pad
    }

    fn right(&self) -> f32 {
        self.x + self.left_gap + self.fill_width() + self.right_gap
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
    if v.inlays.is_empty() {
        return None;
    }
    let line = buffer.line(index)?;
    if line.len_bytes() > LONG_LINE_BYTES {
        return None;
    }
    let len = line.len_bytes() - usize::from(index + 1 < buffer.line_count());
    let hints = v.inlays.on_row(start..=start + len);
    let hints = match limit {
        Some(limit) => &hints[..hints.partition_point(|hint| hint.byte - start < limit)],
        None => hints,
    };
    if hints.is_empty() {
        return None;
    }

    let source = line.to_string();
    let source = source.trim_end_matches('\n');
    let mut groups = hints
        .chunk_by(|a, b| a.byte == b.byte)
        .map(|group| (group[0].byte - start, group))
        .filter(|(anchor, _)| source.is_char_boundary(*anchor))
        .peekable();
    groups.peek()?;

    let mut parts = Vec::new();
    let mut pills = Vec::new();
    let mut cursor = 0;
    let mut column = 0;
    let mut x = 0.;
    // Keep the final text piece even when empty, so a hit past an end-of-row
    // pill still resolves to the source line end.
    for (anchor, group) in groups.chain([(len, &[][..])]) {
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
        for hint in group {
            let pill = Pill::new(hint, anchor, x, a, window);
            x = pill.right();
            pills.push(pill);
        }
        cursor = anchor;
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

#[cfg(test)]
thread_local! {
    static LABELS_SHAPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::{LABELS_SHAPED, row};
    use crate::{
        editor::{Row, SHAPED_TEXT},
        foundation::Foundation,
        input::tests::setup,
        state::{
            editor::{LONG_LINE_BYTES, Viewport, expand_tabs},
            lsp::InlayHint,
        },
        theme_adapter::ThemeAdapter,
    };
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use tempest_lsp::inlay_hints::Kind;
    use tempest_text::Buffer;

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

    fn draw(visual: &mut VisualTestContext) {
        SHAPED_TEXT.with(|calls| calls.borrow_mut().clear());
        LABELS_SHAPED.with(|count| count.set(0));
        visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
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

    fn hinted_row(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        source: &str,
        tab_width: usize,
    ) -> Row {
        let inlays = owner.read_with(visual, |view, _| {
            view.documents.active().unwrap().inlay_hints.snapshot()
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
    fn rows_over_the_long_line_limit_shape_no_labels(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = setup(cx, &vec![b'x'; LONG_LINE_BYTES + 1]);
        set_hints(&owner, &mut visual, [hint(1, Kind::Type, ": string")]);
        draw(&mut visual);
        LABELS_SHAPED.with(|count| assert_eq!(count.get(), 0));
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
}
