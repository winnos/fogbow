use super::{DisplayRow, Layout};
use crate::{
    state::{documents::Document, editor::Viewport, indent_guides, settings::Settings},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Bounds, Pixels, Point, Window, fill, point, size};
use std::ops::Range;
use tempest_text::Buffer;

pub(super) struct Snapshot {
    levels: Vec<u32>,
    active: Option<(u32, Range<usize>)>,
    spacing: f32,
}

impl Snapshot {
    pub(super) fn new(
        doc: &Document,
        settings: &Settings,
        buffer: &Buffer,
        version: (u64, u64),
        rows: &[DisplayRow],
        caret_line: usize,
        cell: f32,
    ) -> Self {
        let indent = doc.indentation(settings);
        let configured = doc
            .editorconfig
            .as_ref()
            .and_then(|config| config.indent_size)
            .map(|_| indent.size);
        let unit = doc
            .views
            .indent_unit
            .unit(version, configured, buffer, indent.size);
        let mut levels = Vec::with_capacity(rows.len());
        for run in rows.chunk_by(|a, b| b.index <= a.index + 1) {
            let start = run[0].index;
            let end = run[run.len() - 1].index + 1;
            let logical = indent_guides::levels(buffer, start..end, unit, indent.tab_width);
            levels.extend(run.iter().map(|row| logical[row.index - start]));
        }
        Self {
            levels,
            active: indent_guides::active(buffer, caret_line, unit, indent.tab_width),
            spacing: unit as f32 * cell,
        }
    }
}

pub(super) fn paint(
    layout: &Layout,
    guides: &Snapshot,
    text_origin: Point<Pixels>,
    viewport: &Viewport,
    theme: &ThemeAdapter,
    window: &mut Window,
) {
    let hairline = theme.scales.border.hairline;
    let colors = &theme.theme.color;
    let first = ((viewport.x - hairline) / guides.spacing).ceil() as u32;
    let end = ((viewport.x + viewport.width) / guides.spacing).ceil() as u32;
    for (row, &level) in layout.rows.iter().zip(&guides.levels) {
        let y = text_origin.y
            + length(layout.top + row.display as f32 * layout.line_height - viewport.y);
        for guide in first..level.min(end) {
            let active = guides
                .active
                .as_ref()
                .is_some_and(|(level, lines)| *level == guide + 1 && lines.contains(&row.index));
            let ink = if active {
                colors.editor_indent_guide_active
            } else {
                colors.editor_indent_guide
            };
            let x = text_origin.x + length(guide as f32 * guides.spacing - viewport.x);
            window.paint_quad(fill(
                Bounds::new(
                    point(x, y),
                    size(length(hairline), length(layout.line_height)),
                ),
                color(ink),
            ));
            #[cfg(test)]
            crate::indent_guides_tests::observe_guide(
                row.index,
                guide + 1,
                ink == colors.editor_indent_guide_active,
            );
        }
    }
}
