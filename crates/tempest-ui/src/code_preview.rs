//! Read-only code preview lines.

use crate::{
    state::editor::{display_byte, expand_tabs},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::ops::Range;
use tempest_text::Buffer;

pub(crate) struct Style<'a> {
    pub a: &'a ThemeAdapter,
    pub line_height: Pixels,
    pub tab_width: usize,
    pub skip: usize,
    pub bytes: usize,
}

impl Style<'_> {
    pub(crate) fn text_run(&self, len: usize) -> TextRun {
        TextRun {
            len,
            font: self.a.font(true, &self.a.scales.typography.code_md, false),
            color: color(self.a.theme.color.text_primary),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }
}

pub(crate) struct Line {
    pub text: String,
    pub range: Range<usize>,
    tabs: Vec<(usize, usize)>,
}

pub(crate) fn line(buffer: &Buffer, line: usize, style: &Style<'_>) -> Line {
    let line_start = buffer.line_to_byte(line);
    let line_end = buffer.line_to_byte(line.saturating_add(1));
    let mut start = line_start.saturating_add(style.skip).min(line_end);
    let mut end = start.saturating_add(style.bytes).min(line_end);
    while !buffer.is_char_boundary(start) {
        start += 1;
    }
    while !buffer.is_char_boundary(end) {
        end -= 1;
    }
    let part = buffer.slice(start..end.max(start)).unwrap().to_string();
    let part = part.strip_suffix('\n').unwrap_or(&part);
    let (text, tabs) = expand_tabs(part, style.tab_width);
    Line {
        text,
        range: start..start + part.len(),
        tabs,
    }
}

impl Line {
    pub(crate) fn display(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let left = range.start.max(self.range.start);
        let right = range.end.min(self.range.end);
        if left > right || (left == right && !range.is_empty()) {
            return None;
        }
        Some(
            display_byte(left - self.range.start, &self.tabs)
                ..display_byte(right - self.range.start, &self.tabs),
        )
    }
}

pub(crate) struct Marks {
    pub highlights: Vec<(Range<usize>, bool)>,
    pub runs: Option<Vec<TextRun>>,
    pub change: Option<(Range<usize>, Range<usize>)>,
}

pub(crate) fn row(
    id: ElementId,
    selector: String,
    number: Option<(usize, usize)>,
    line: Line,
    marks: Marks,
    style: &Style<'_>,
) -> Stateful<Div> {
    row_with_current_colors(id, selector, number, line, marks, style, None)
}

pub(crate) fn occurrence_row(
    id: ElementId,
    selector: String,
    number: Option<(usize, usize)>,
    line: Line,
    marks: Marks,
    style: &Style<'_>,
) -> Stateful<Div> {
    let colors = &style.a.theme.color;
    row_with_current_colors(
        id,
        selector,
        number,
        line,
        marks,
        style,
        Some((
            color(colors.editor_occurrence),
            color(colors.editor_occurrence_border),
        )),
    )
}

fn row_with_current_colors(
    id: ElementId,
    selector: String,
    number: Option<(usize, usize)>,
    line: Line,
    marks: Marks,
    style: &Style<'_>,
    current: Option<(Hsla, Hsla)>,
) -> Stateful<Div> {
    let a = style.a;
    let s = &a.scales;
    let c = &a.theme.color;
    let Marks {
        highlights,
        runs,
        change,
    } = marks;
    let text = line.text;
    let runs = runs.unwrap_or_else(|| vec![style.text_run(text.len())]);
    let code_size = length(s.typography.code_md.size);
    let height = style.line_height;
    let matched = color(c.editor_find_match);
    let selected = color(c.editor_find_match_current);
    let border = color(c.editor_find_match_current_border);
    let (selected, border) = current.unwrap_or((selected, border));
    let hairline = length(s.border.hairline);
    let removed = color(c.diff_removed_background);
    let added = color(c.diff_added_background);
    div()
        .id(id)
        .debug_selector(move || selector)
        .h(height)
        .w_full()
        .flex()
        .items_center()
        .gap(length(s.space.step_2))
        .px(length(s.space.step_2))
        .when_some(number, |el, (number, width)| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_right()
                    .text_color(color(c.editor_line_number))
                    .font_family(a.code_family())
                    .text_size(code_size)
                    .child(format!("{number:>width$}")),
            )
        })
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let shaped =
                        window
                            .text_system()
                            .shape_line(text.into(), code_size, &runs, None);
                    if let Some((old, new)) = change {
                        for (range, background) in [(old, removed), (new, added)] {
                            let left = shaped.x_for_index(range.start);
                            let right = shaped.x_for_index(range.end);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(bounds.origin.x + left, bounds.origin.y),
                                    size((right - left).max(hairline), height),
                                ),
                                background,
                            ));
                        }
                    }
                    for (range, current) in highlights {
                        let left = shaped.x_for_index(range.start);
                        let right = shaped.x_for_index(range.end);
                        let rect = Bounds::new(
                            point(bounds.origin.x + left.min(right), bounds.origin.y),
                            size((right - left).abs().max(hairline), height),
                        );
                        window.paint_quad(if current {
                            quad(
                                rect,
                                Pixels::ZERO,
                                selected,
                                hairline,
                                border,
                                BorderStyle::default(),
                            )
                        } else {
                            fill(rect, matched)
                        });
                    }
                    let _ = shaped.paint(bounds.origin, height, TextAlign::Left, None, window, cx);
                },
            )
            .flex_1()
            .min_w(length(s.space.step_0))
            .h_full(),
        )
}

#[cfg(test)]
mod tests {
    use super::{Style, line};
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::Pixels;
    use tempest_text::Buffer;

    fn style(a: &ThemeAdapter, skip: usize, bytes: usize) -> Style<'_> {
        Style {
            a,
            line_height: Pixels::ZERO,
            tab_width: 4,
            skip,
            bytes,
        }
    }

    #[test]
    fn line_skips_and_clips_on_utf8_boundaries() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let slice = line(&Buffer::new("x\nébcế\n"), 1, &style(&a, 1, 5));
        assert_eq!(slice.text, "bc");
        assert_eq!(slice.range, 4..6);
    }

    #[test]
    fn tabs_expand_and_display_ranges_follow_the_tab_stops() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let slice = line(&Buffer::new("header\nx\tế\tz\n"), 1, &style(&a, 0, 100));
        assert_eq!(slice.text, "x   ế   z");
        assert_eq!(slice.range, 7..14);
        assert_eq!(slice.display(&(8..12)), Some(1..7));
        assert_eq!(slice.display(&(12..13)), Some(7..10));
    }

    #[test]
    fn display_excludes_ranges_outside_the_slice() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let slice = line(&Buffer::new("abcdef\n"), 0, &style(&a, 2, 3));
        assert_eq!(slice.display(&(0..1)), None);
        assert_eq!(slice.display(&(1..2)), None);
        assert_eq!(slice.display(&(5..6)), None);
        assert_eq!(slice.display(&(6..7)), None);
    }

    #[test]
    fn display_clips_ranges_at_both_slice_edges() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let slice = line(&Buffer::new("abcdef\n"), 0, &style(&a, 2, 3));
        assert_eq!(slice.display(&(1..4)), Some(0..2));
        assert_eq!(slice.display(&(4..6)), Some(2..3));
    }

    #[test]
    fn display_preserves_an_empty_range_at_the_caret() {
        let a = ThemeAdapter::new(Appearance::Dark);
        let slice = line(&Buffer::new("a\tb\n"), 0, &style(&a, 0, 100));
        assert_eq!(slice.display(&(2..2)), Some(4..4));
        assert_eq!(slice.display(&(3..3)), Some(5..5));
        assert_eq!(slice.display(&(4..4)), None);
    }
}
