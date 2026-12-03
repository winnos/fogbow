//! Shape and paint the pinned first display rows over the editor.
use super::*;
use crate::state::{sticky::stack, syntax::syntax_language, wrap::WrapMap};

pub(super) struct View<'a> {
    pub editor: &'a EditorElement,
    pub doc: &'a Document,
    pub folds: &'a DisplayMap,
    pub wrap: Option<&'a WrapMap>,
    pub max: usize,
}

impl View<'_> {
    fn first_display(&self, line: usize) -> usize {
        self.wrap.map_or_else(
            || self.folds.to_display(line),
            |map| map.first_display(line),
        )
    }

    pub fn layout(
        &self,
        v: &mut Viewport,
        cell: f32,
        reveal: Option<(usize, crate::state::wrap::Affinity)>,
        a: &ThemeAdapter,
        window: &Window,
    ) -> Vec<Header> {
        let line_height = a.scales.typography.code_md.line;
        let mut headers = self.headers(v, line_height);
        // Revealing into a deeper scope can grow the inset on this frame.
        if let Some((byte, affinity)) = reveal {
            let buffer = &self.editor.buffer;
            let display = self.wrap.map_or_else(
                || self.folds.to_display(buffer.byte_to_line(byte)),
                |map| map.locate(buffer, byte, affinity).display,
            );
            let target_y = display as f32 * line_height;
            while !headers.is_empty() && v.y > 0. {
                let top = (target_y - headers.len() as f32 * line_height).max(0.);
                if top >= v.y {
                    break;
                }
                v.scroll_to(v.x, top);
                headers = self.headers(v, line_height);
            }
        }
        self.shape_headers(&headers, v, cell, a, window)
    }

    fn headers(&self, v: &mut Viewport, line_height: f32) -> Vec<usize> {
        let doc = self.doc;
        let buffer = &self.editor.buffer;
        let Some(language) = syntax_language(&doc.path, doc.buffer.as_ref()) else {
            v.sticky = Default::default();
            return Vec::new();
        };
        if v.sticky.language != Some(language.id) {
            v.sticky = crate::state::sticky::Headers {
                language: Some(language.id),
                ..Default::default()
            };
        }
        let top = (v.y / line_height).floor() as usize;
        if let Some(jump) = v.sticky.jump {
            let jump = self.first_display(buffer.byte_to_line(jump.min(buffer.len_bytes())));
            if jump as f32 * line_height == v.y {
                return Vec::new();
            }
            v.sticky.jump = None;
        }
        let max = self
            .max
            .min(((v.height / line_height).floor() as usize).saturating_sub(1));
        let Some(tree) = doc
            .syntax
            .tree(doc.version)
            .filter(|_| self.editor.usages.preview.is_none())
        else {
            return v.sticky.bytes.iter().copied().take(max).collect();
        };
        let row_count = self.wrap.map_or_else(
            || self.folds.display_rows(buffer.line_count()),
            WrapMap::display_rows,
        );
        let byte_at_row = |display| {
            self.wrap.map_or_else(
                || {
                    self.folds
                        .text_line(display)
                        .map(|line| buffer.line_to_byte(line))
                },
                |map| {
                    let slice = map.row_at(buffer, display);
                    (!slice.lens).then_some(slice.bytes.start)
                },
            )
        };
        let mut scopes = |display| {
            if display >= row_count {
                return Vec::new();
            }
            // Keep the enclosing scopes when the probe crosses the blank row
            // above a declaration. Header positions still refer to text rows.
            let byte = byte_at_row(display).or_else(|| byte_at_row(display + 1));
            let Some(byte) = byte else { return Vec::new() };
            tempest_syntax::sticky::scopes_at(tree, language.id, byte)
                .into_iter()
                .filter_map(|scope| {
                    let header = buffer.byte_to_line(scope.header);
                    if self.folds.is_hidden(header) {
                        return None;
                    }
                    let end = scope.end.saturating_sub(1);
                    let end_row = self.wrap.map_or_else(
                        || self.folds.to_display(buffer.byte_to_line(end)),
                        |map| map.locate(buffer, end, Default::default()).display,
                    );
                    Some((self.first_display(header), end_row))
                })
                .collect()
        };
        let headers = stack(&mut scopes, top, max)
            .into_iter()
            .filter_map(byte_at_row)
            .collect::<Vec<_>>();
        v.sticky.bytes.clone_from(&headers);
        headers
    }
    fn shape_headers(
        &self,
        headers: &[usize],
        v: &mut Viewport,
        cell: f32,
        a: &ThemeAdapter,
        window: &Window,
    ) -> Vec<Header> {
        let editor = self.editor;
        let buffer = &editor.buffer;
        let mut painted: Vec<Header> = Vec::new();
        for &byte in headers {
            let mut shifted = byte;
            if let Some(record) = &editor.usages.preview {
                for edit in &record.edits {
                    shifted = crate::state::editor_groups::shift_anchor(shifted, edit);
                }
            }
            let index = buffer.byte_to_line(shifted.min(buffer.len_bytes()));
            if self.folds.is_hidden(index) || painted.last().is_some_and(|row| row.index == index) {
                continue;
            }
            let display = self.first_display(index);
            let start = buffer.line_to_byte(index);
            let parts = if let Some(wrap) = self.wrap {
                let slice = wrap::first_row(wrap, buffer, index, v, cell, a, window);
                vec![wrap::shape_row(
                    buffer,
                    &slice,
                    v.tab_width,
                    &editor.syntax,
                    &[],
                    a,
                    window,
                )]
            } else if let Some(segments) = line_index(buffer, index, cell, v, a, window) {
                segments.parts[segments.visible(v.x, v.width)]
                    .iter()
                    .map(|part| {
                        shape_coloured_part(buffer, start, part, &editor.syntax, &[], a, window)
                    })
                    .collect()
            } else {
                let source = buffer.line(index).unwrap().to_string();
                let source = source.trim_end_matches('\n');
                let (text, tabs) = expand_tabs(source, v.tab_width);
                let text = shape_code(
                    text,
                    start..start + source.len(),
                    &tabs,
                    &editor.syntax,
                    &[],
                    a,
                    window,
                );
                vec![TextSegment {
                    source: 0..source.len(),
                    x: 0.,
                    text,
                    tabs,
                }]
            };
            let number = (index + 1).to_string();
            painted.push(Header {
                byte,
                display,
                index,
                start,
                parts,
                number: shape(
                    number.clone(),
                    color(a.theme.color.editor_line_number),
                    a,
                    window,
                ),
                hover_number: shape(number, color(a.theme.color.text_secondary), a, window),
            });
        }
        painted
    }
}

pub(super) struct Header {
    pub byte: usize,
    pub display: usize,
    index: usize,
    start: usize,
    parts: Vec<TextSegment>,
    number: ShapedLine,
    hover_number: ShapedLine,
}

impl Header {
    pub fn ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.parts
            .iter()
            .map(|part| self.start + part.source.start..self.start + part.source.end)
    }
}

pub(super) fn syntax_ranges(rows: &[DisplayRow], headers: &[Header]) -> Vec<Range<usize>> {
    let mut text = rows
        .iter()
        .flat_map(|row| {
            row.parts
                .iter()
                .map(|part| row.start + part.source.start..row.start + part.source.end)
        })
        .peekable();
    let mut pinned = headers.iter().flat_map(Header::ranges).peekable();
    let ordered = std::iter::from_fn(|| {
        if pinned
            .peek()
            .is_some_and(|pinned| text.peek().is_none_or(|text| pinned.start <= text.start))
        {
            pinned.next()
        } else {
            text.next()
        }
    });
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for range in ordered.filter(|range| !range.is_empty()) {
        if let Some(previous) = ranges
            .last_mut()
            .filter(|previous| previous.end + 1 >= range.start)
        {
            previous.end = previous.end.max(range.end);
        } else {
            ranges.push(range);
        }
    }
    ranges
}

pub(super) fn hit(
    bounds: Bounds<Pixels>,
    top: f32,
    line_height: f32,
    count: usize,
    position: Point<Pixels>,
) -> Option<usize> {
    let y = f32::from(position.y - bounds.origin.y) - top;
    let row = (y / line_height) as usize;
    (bounds.contains(&position) && y >= 0. && row < count).then_some(row)
}

/// The editor's paint clip: with headers pinned, text scrolled under the top inset stays hidden
/// so the inset keeps the editor background above the stack.
pub(super) fn clip(layout: &Layout, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    if layout.sticky.is_empty() {
        return bounds;
    }
    let inset = length(layout.top.min(f32::from(bounds.size.height)));
    Bounds::new(
        point(bounds.origin.x, bounds.origin.y + inset),
        size(bounds.size.width, bounds.size.height - inset),
    )
}

pub(super) fn paint(
    layout: &Layout,
    bounds: Bounds<Pixels>,
    scroll_x: f32,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &mut App,
    #[cfg(test)] pane: crate::state::editor_groups::GroupId,
) {
    #[cfg(test)]
    observe(pane, layout);
    if layout.sticky.is_empty() {
        return;
    }
    #[cfg(test)]
    crate::sticky_lines_tests::observe_panel(pane, bounds.origin.y + length(layout.top));
    let c = &a.theme.color;
    let line = length(layout.line_height);
    let hairline = length(a.scales.border.hairline);
    let top = bounds.origin.y + length(layout.top);
    let hover = hit(
        bounds,
        layout.top,
        layout.line_height,
        layout.sticky.len(),
        window.mouse_position(),
    )
    .filter(|_| layout.hitbox.is_hovered(window));
    let number_right = bounds.origin.x + length(layout.lanes.numbers.end);
    let text_left = bounds.origin.x + length(layout.lanes.width);
    for (index, row) in layout.sticky.iter().enumerate() {
        let y = top + line * index as f32;
        let hovered = hover == Some(index);
        window.paint_quad(fill(
            Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, line)),
            color(if hovered {
                c.editor_sticky_hover
            } else {
                c.editor_sticky_background
            }),
        ));
        let number = if hovered {
            &row.hover_number
        } else {
            &row.number
        };
        number
            .paint(
                point(number_right - number.width(), y),
                line,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .expect("sticky number paint");
        let text_bounds = Bounds::new(
            point(text_left, y),
            size(
                (bounds.size.width - length(layout.lanes.width)).max(Pixels::ZERO),
                line,
            ),
        );
        window.with_content_mask(
            Some(ContentMask {
                bounds: text_bounds,
            }),
            |window| {
                for part in &row.parts {
                    part.text
                        .paint(
                            point(text_left + length(part.x - scroll_x), y),
                            line,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .expect("sticky text paint");
                }
            },
        );
    }
    let y = top + line * layout.sticky.len() as f32 - hairline;
    window.paint_quad(fill(
        Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, hairline)),
        color(c.editor_sticky_separator),
    ));
}

#[cfg(test)]
fn observe(pane: crate::state::editor_groups::GroupId, layout: &Layout) {
    crate::sticky_lines_tests::observe_rows(pane, || {
        layout
            .sticky
            .iter()
            .map(|row| crate::sticky_lines_tests::PaintedHeader {
                line: row.index,
                number: row.number.text.to_string(),
                bytes: row.ranges().collect(),
            })
            .collect()
    });
}
