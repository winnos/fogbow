use super::Row;
use crate::{
    state::{
        diagnostics::{Diagnostic, Severity, Target, Underline},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{BorderStyle, Bounds, Pixels, Point, UnderlineStyle, Window, fill, point, quad, size};

pub(super) struct Geometry {
    pub document: u64,
    pub version: u64,
    pub origin: Point<Pixels>,
    pub clip: Bounds<Pixels>,
}
pub(super) fn paint_row(
    row: &Row,
    entries: &[Diagnostic],
    geometry: Geometry,
    a: &ThemeAdapter,
    window: &mut Window,
) -> Vec<Target> {
    let mut targets = Vec::new();
    let s = &a.scales;
    let font = window
        .text_system()
        .resolve_font(&a.font(true, &s.typography.code_md, false));
    let baseline = window.text_system().baseline_offset(
        font,
        length(s.typography.code_md.size),
        length(s.typography.code_md.line),
    );
    for d in entries {
        for part in &row.parts {
            let start = d.range.start.max(row.start + part.source.start);
            let end = d.range.end.min(row.start + part.source.end);
            if start > end
                || (start == end
                    && !(d.range.is_empty()
                        && d.range.start == start
                        && start >= row.start + part.source.start
                        && start <= row.start + part.source.end))
            {
                continue;
            }
            let left = geometry.origin.x + length(part.x_for_byte(start - row.start));
            let right = geometry.origin.x + length(part.x_for_byte(end - row.start));
            let right = right.max(left + length(s.metric.squiggle_thickness));
            // The renderer gives waves a three-stroke envelope. Keep that
            // envelope inside the row, including the last fully visible row.
            let height = s.metric.squiggle_thickness
                * if d.severity.decoration_style() == Underline::Wavy {
                    3.
                } else {
                    1.
                };
            let y = geometry.origin.y
                + (baseline + length(s.metric.squiggle_offset))
                    .min(length(s.typography.code_md.line - height));
            let width = right - left;
            let ink = color(d.severity.color(&a.theme.color));
            match d.severity.decoration_style() {
                Underline::Dotted => {
                    let mut x = left;
                    while x < right {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(x, y),
                                size(
                                    length(s.metric.squiggle_dot).min(right - x),
                                    length(s.metric.squiggle_thickness),
                                ),
                            ),
                            ink,
                        ));
                        x += length(s.metric.squiggle_wavelength);
                    }
                }
                style => window.paint_underline(
                    point(left, y),
                    width,
                    &UnderlineStyle {
                        thickness: length(s.metric.squiggle_thickness),
                        color: Some(ink),
                        wavy: style == Underline::Wavy,
                    },
                ),
            }
            let hit = Bounds::new(
                point(left, geometry.origin.y),
                size(width, length(s.typography.code_md.line)),
            )
            .intersect(&geometry.clip);
            if hit.size.width > length(s.space.step_0) && hit.size.height > length(s.space.step_0) {
                targets.push(Target {
                    document: geometry.document,
                    version: geometry.version,
                    diagnostic: d.clone(),
                    related: Vec::new(),
                    bounds: Rect {
                        x: hit.origin.x.into(),
                        y: hit.origin.y.into(),
                        width: hit.size.width.into(),
                        height: hit.size.height.into(),
                    },
                });
            }
        }
    }
    targets
}
pub(super) fn paint_marker(
    row: &[Diagnostic],
    hidden: Option<Severity>,
    origin: Point<Pixels>,
    a: &ThemeAdapter,
    window: &mut Window,
    #[cfg(test)] row_index: usize,
) {
    let Some(severity) = row
        .iter()
        .map(|diagnostic| diagnostic.severity)
        .chain(hidden)
        .min()
    else {
        return;
    };
    let s = &a.scales;
    let ink = color(severity.color(&a.theme.color));
    let bounds = Bounds::new(
        origin
            + point(
                length(
                    s.metric.gutter_pad_left
                        + (s.metric.gutter_marker_lane - s.metric.gutter_marker_dot) / 2.,
                ),
                length((s.typography.code_md.line - s.metric.gutter_marker_dot) / 2.),
            ),
        size(
            length(s.metric.gutter_marker_dot),
            length(s.metric.gutter_marker_dot),
        ),
    );
    window.paint_quad(quad(
        bounds,
        length(s.metric.gutter_marker_dot / 2.),
        ink,
        length(s.space.step_0),
        ink,
        BorderStyle::Solid,
    ));
    #[cfg(test)]
    crate::git_gutter_tests::observe_diagnostic(row_index, bounds);
}
