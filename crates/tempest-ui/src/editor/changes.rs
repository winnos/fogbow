use super::{chevron_strip, shape};
use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        editor::gutter_width,
        git_markers::{ChangeKind, Marker, Markers},
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill},
};
use gpui::{BorderStyle, Bounds, Context, Pixels, Point, Window, fill, point, quad, size};
use std::ops::Range;

#[derive(Clone)]
pub(super) struct RowChange {
    pub(crate) marker: Marker,
    pub(crate) represented_rows: Range<usize>,
    pub(super) selected: bool,
}

pub(crate) struct MarkerPress {
    pub(crate) document: DocumentId,
    pub(crate) row: usize,
    pub(crate) marker: Marker,
    pub(crate) represented_rows: Range<usize>,
    pub(crate) anchor: Bounds<Pixels>,
}

pub(super) fn row_change(markers: &Markers, row: usize, next: Option<usize>) -> Option<RowChange> {
    let end = next.unwrap_or(row + 1);
    let marker = markers.at_row(row).or_else(|| {
        (row + 1 < end)
            .then(|| markers.hidden_in(row + 1..end).next())
            .flatten()
    })?;
    Some(RowChange {
        marker: marker.clone(),
        represented_rows: row..end,
        selected: false,
    })
}

pub(super) fn change_lane_rect(strip: Bounds<Pixels>, lane: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(strip.origin.x - length(lane), strip.origin.y),
        size(length(lane), strip.size.height),
    )
}

pub(super) fn change_hit_rect(strip: Bounds<Pixels>, lane: f32) -> Bounds<Pixels> {
    // Enlarge toward the line numbers. The fold strip takes the entire space to the right.
    change_lane_rect(strip, lane + f32::from(strip.size.width))
}

pub(super) fn paint_change(
    change: &RowChange,
    strip: Bounds<Pixels>,
    lane: f32,
    row: usize,
    a: &ThemeAdapter,
    window: &mut Window,
) {
    let area = change_lane_rect(strip, lane);
    let s = &a.scales;
    let width = length(s.metric.gutter_change_bar);
    let hairline = length(s.border.hairline);
    let bar = match change.marker.kind {
        ChangeKind::Deleted => Bounds::new(
            point(area.origin.x, area.origin.y - hairline),
            size(area.size.width, length(s.border.indicator)),
        ),
        _ => Bounds::new(
            point(
                area.origin.x + (area.size.width - width) / 2.,
                area.origin.y,
            ),
            size(width, area.size.height),
        ),
    };
    let colors = &a.theme.color;
    let ink = color(match change.marker.kind {
        ChangeKind::Added => colors.git_added,
        ChangeKind::Modified => colors.git_modified,
        ChangeKind::Deleted => colors.git_deleted,
    });
    if change.marker.staged {
        window.paint_quad(quad(
            bar,
            length(s.space.step_0),
            no_fill(),
            hairline,
            ink,
            BorderStyle::Solid,
        ));
    } else {
        window.paint_quad(fill(bar, ink));
    }
    if change.selected {
        window.paint_quad(quad(
            area,
            length(s.space.step_0),
            no_fill(),
            hairline,
            color(colors.focus_ring),
            BorderStyle::Solid,
        ));
        #[cfg(test)]
        crate::git_gutter_tests::observe_outline(row);
    }
    #[cfg(test)]
    crate::git_gutter_tests::observe_change(row, &change.marker, bar, area);
    #[cfg(not(test))]
    let _ = row;
}

impl Foundation {
    pub(crate) fn change_lane_width(&self, doc: &Document, a: &ThemeAdapter) -> f32 {
        if self
            .git
            .marker_root
            .as_ref()
            .is_some_and(|root| doc.path.starts_with(root))
        {
            a.scales.metric.gutter_change_lane
        } else {
            0.
        }
    }

    pub(super) fn change_press_at(
        &mut self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.input.drag = None;
        self.input.drag_additive = false;
        let Some(target) = self.change_target_at(press, bounds, window, cx) else {
            return;
        };
        self.git.marker_press = Some(target);
        cx.notify();
    }

    fn change_target_at(
        &self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<MarkerPress> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let map = self.visible_display_map(None)?;
        let a = cx.global::<ThemeAdapter>();
        let lane = self.change_lane_width(doc, a);
        let s = &a.scales;
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        let gutter = gutter_width(
            buffer.line_count(),
            cell,
            s.metric.gutter_number_min_digits as usize,
            s.metric.gutter_pad_left
                + s.metric.gutter_marker_lane
                + s.metric.gutter_pad_right
                + lane,
        );
        let mut viewport = doc.viewport.borrow_mut();
        self.settle_input_viewport(
            buffer,
            &doc.selections,
            None,
            &map,
            &mut viewport,
            cell,
            a,
            window,
        );
        let line = s.typography.code_md.line;
        let y = f32::from(press.y - bounds.origin.y) - s.space.step_1 + viewport.y;
        if lane == 0. || y < 0. || y >= map.display_rows(buffer.line_count()) as f32 * line {
            return None;
        }
        let display = (y / line).floor() as usize;
        let row = map.to_buffer(display);
        let strip = chevron_strip(
            bounds.origin.x + length(gutter),
            bounds.origin.y + length(s.space.step_1 + display as f32 * line - viewport.y),
            a,
        );
        if !change_hit_rect(strip, lane).contains(&press) {
            return None;
        }
        let change = row_change(
            &doc.changes,
            row,
            map.header(row).map(|_| map.to_buffer(display + 1)),
        )?;
        Some(MarkerPress {
            document: doc.id,
            row,
            marker: change.marker,
            represented_rows: change.represented_rows,
            anchor: change_lane_rect(strip, lane),
        })
    }
}
