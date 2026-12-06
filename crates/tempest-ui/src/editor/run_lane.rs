use super::{chevron_strip, shape};
use crate::{
    foundation::Foundation,
    state::{documents::Document, editor::GutterLanes, tooltip::Rect},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{App, Bounds, Context, Pixels, Point, Window, point, size};
use tempest_test::Status;

pub(super) fn lane_bounds(
    left: Pixels,
    strip: Bounds<Pixels>,
    lanes: &GutterLanes,
) -> Bounds<Pixels> {
    Bounds::new(
        point(left + length(lanes.run.start), strip.origin.y),
        size(length(lanes.run.end - lanes.run.start), strip.size.height),
    )
}

pub(super) fn paint_run_icon(
    status: Status,
    lane: Bounds<Pixels>,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &App,
    row: usize,
) {
    let c = &a.theme.color;
    let (path, ink) = match status {
        Status::Unknown => ("icons/play.svg", c.test_idle),
        Status::Passed => ("icons/circle-check.svg", c.test_passed),
        Status::Failed => ("icons/circle-x.svg", c.test_failed),
        Status::Skipped | Status::Todo => ("icons/circle.svg", c.test_skipped),
        Status::Running => ("icons/loader-circle.svg", c.test_running),
    };
    let bytes = crate::assets::ICONS
        .iter()
        .find_map(|(name, bytes)| (*name == path).then_some(*bytes))
        .expect("shipped test icon");
    let padding = length(a.scales.metric.gutter_run_padding_left);
    let glyph_lane = Bounds::new(
        point(lane.origin.x + padding, lane.origin.y),
        size(lane.size.width - padding, lane.size.height),
    );
    let glyph = length(a.scales.metric.gutter_run_icon_size)
        .min(glyph_lane.size.width)
        .min(lane.size.height);
    let bounds = Bounds::new(
        glyph_lane.center() - point(glyph / 2., glyph / 2.),
        size(glyph, glyph),
    );
    if let Err(error) = window.paint_svg(
        bounds,
        path.into(),
        Some(bytes),
        Default::default(),
        color(ink),
        cx,
    ) {
        log::error!("could not paint the test gutter icon: {error}");
        return;
    }
    #[cfg(test)]
    crate::run_lane_tests::observe_run_icon(row, status, path, bounds);
    #[cfg(not(test))]
    let _ = row;
}

impl Foundation {
    pub(crate) fn run_lane_width(&self, doc: &Document, a: &ThemeAdapter) -> f32 {
        if self.cargo_main_row(doc).is_some() {
            return a.scales.metric.gutter_run_lane + a.scales.metric.gutter_run_padding_left;
        }
        if self.has_rust_test_gutter(doc) {
            return a.scales.metric.gutter_run_lane + a.scales.metric.gutter_run_padding_left;
        }
        if !doc.is_diff()
            && doc.merge().is_none()
            && (crate::state::test_subject::is_test_path(&doc.path)
                || (self.server_trust() == Some(true)
                    && crate::python_tests::is_test_path(&doc.path)))
        {
            a.scales.metric.gutter_run_lane + a.scales.metric.gutter_run_padding_left
        } else {
            0.
        }
    }

    pub(super) fn run_press_at(
        &mut self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.drag = None;
        self.input.drag_additive = false;
        let target = (|| {
            let doc = self.documents.active()?;
            let buffer = doc.buffer.as_ref()?;
            let map = self.visible_display_map(None)?;
            let a = self.editor_theme(cx);
            let scales = &a.scales;
            let cell = shape("0".into(), color(a.theme.color.text_primary), a, window)
                .width()
                .into();
            let lanes = self.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
            if !lanes.run.contains(&f32::from(press.x - bounds.origin.x)) {
                return None;
            }
            let mut viewport = doc.viewport.borrow_mut();
            viewport.sync_segments(
                (doc.version, self.input.composition_generation),
                doc.indentation(&self.settings).tab_width,
            );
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
            let line = scales.typography.code_md.line;
            let y = f32::from(press.y - bounds.origin.y) - scales.space.step_1 + viewport.y;
            if y < 0. || y >= map.display_rows(buffer.line_count()) as f32 * line {
                return None;
            }
            let display = (y / line).floor() as usize;
            let top =
                bounds.origin.y + length(scales.space.step_1 + display as f32 * line - viewport.y);
            let strip = chevron_strip(bounds.origin.x + length(lanes.width), top, a);
            Some((
                map.text_line(display)?,
                lane_bounds(bounds.origin.x, strip, &lanes),
            ))
        })();
        if let Some((row, anchor)) = target {
            self.focus_editor(window, cx);
            if self.open_cargo_gutter_menu(row, rect(anchor), cx) {
                return;
            }
            self.open_test_run_menu(row, rect(anchor), self.test_run_disabled_reason(), cx);
        }
    }

    pub(crate) fn run_gutter_menu_anchor(
        &self,
        row: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Rect> {
        let (id, bounds) = self.input.bounds?;
        let doc = self.documents.active().filter(|doc| doc.id == id)?;
        let buffer = doc.buffer.as_ref()?;
        let a = self.editor_theme(cx);
        let cell = shape("0".into(), color(a.theme.color.text_primary), a, window)
            .width()
            .into();
        let lanes = self.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
        let display = self.visible_display_map(None)?.to_display(row);
        let top = a.scales.space.step_1 + display as f32 * a.scales.typography.code_md.line
            - doc.viewport.borrow().y;
        let strip = chevron_strip(
            bounds.origin.x + length(lanes.width),
            bounds.origin.y + length(top),
            a,
        );
        Some(rect(lane_bounds(bounds.origin.x, strip, &lanes)))
    }
}

fn rect(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    }
}
