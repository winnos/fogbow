use super::{changes, shape};
use crate::{
    foundation::Foundation,
    state::{
        breakpoints::{BreakpointKind, BreakpointLook, BreakpointRequests, Lines},
        documents::Document,
        editor::GutterLanes,
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill},
};
use gpui::{
    App, BorderStyle, Bounds, Context, Hsla, PathBuilder, Pixels, Point, Window, fill, point, quad,
    size,
};
use std::path::{Path, PathBuf};
use tempest_dap::protocol::SourceBreakpoint;

pub(super) fn numbers_bounds(
    x: Pixels,
    y: Pixels,
    line: f32,
    lanes: &GutterLanes,
) -> Bounds<Pixels> {
    Bounds::new(
        point(x + length(lanes.numbers.start), y),
        size(
            length(lanes.numbers.end - lanes.numbers.start),
            length(line),
        ),
    )
}

pub(super) fn disc_bounds(row: Bounds<Pixels>, a: &ThemeAdapter) -> Bounds<Pixels> {
    let diameter = length(a.scales.metric.gutter_breakpoint_size)
        .min(row.size.width)
        .min(row.size.height);
    let radius = diameter / 2.;
    Bounds::new(
        row.center() - point(radius, radius),
        size(diameter, diameter),
    )
}

pub(super) fn paint_breakpoint(
    look: BreakpointLook,
    kind: BreakpointKind,
    row_bounds: Bounds<Pixels>,
    background: Hsla,
    a: &ThemeAdapter,
    window: &mut Window,
    row: usize,
) {
    // The number remains laid out under the disc, including on multi-digit rows.
    window.paint_quad(fill(row_bounds, background));
    let disc = disc_bounds(row_bounds, a);
    let radius = disc.size.width / 2.;
    let colors = &a.theme.color;
    let (fill, border_width, border) = match look {
        BreakpointLook::Solid => (
            color(colors.breakpoint_enabled),
            length(a.scales.space.step_0),
            no_fill(),
        ),
        BreakpointLook::Ring => (
            no_fill(),
            length(a.scales.border.indicator),
            color(colors.breakpoint_unverified),
        ),
        BreakpointLook::Muted => (
            color(colors.breakpoint_disabled),
            length(a.scales.space.step_0),
            no_fill(),
        ),
    };
    #[cfg(test)]
    crate::breakpoint_gutter_tests::observe_breakpoint(row, look, kind, disc);
    #[cfg(not(test))]
    let _ = row;

    if kind == BreakpointKind::Logpoint {
        let mut diamond = PathBuilder::fill();
        trace_diamond(&mut diamond, disc);
        if look == BreakpointLook::Ring && disc.size.width > border_width * 2. {
            // The inner contour cuts a transparent center out of the diamond.
            trace_diamond(&mut diamond, disc.inset(border_width));
        }
        match diamond.build() {
            Ok(glyph) => {
                #[cfg(test)]
                crate::breakpoint_gutter_tests::observe_path(row, glyph.bounds);
                let ink = if look == BreakpointLook::Ring {
                    border
                } else {
                    fill
                };
                window.paint_path(glyph, ink);
            }
            Err(error) => log::error!("could not paint the breakpoint diamond: {error}"),
        }
        return;
    }

    let circle = quad(disc, radius, fill, border_width, border, BorderStyle::Solid);
    #[cfg(test)]
    crate::breakpoint_gutter_tests::observe_quad(row, &circle);
    window.paint_quad(circle);

    if kind == BreakpointKind::Conditional {
        let ink = color(match look {
            BreakpointLook::Ring => colors.breakpoint_unverified,
            _ => colors.breakpoint_paused_arrow,
        });
        let height = length(a.scales.border.hairline).min(radius / 2.);
        for offset in [-height, height] {
            let center = disc.center() + point(length(a.scales.space.step_0), offset);
            let bar = gpui::fill(Bounds::centered_at(center, size(radius, height)), ink);
            #[cfg(test)]
            crate::breakpoint_gutter_tests::observe_quad(row, &bar);
            window.paint_quad(bar);
        }
    }
}

fn trace_diamond(path: &mut PathBuilder, bounds: Bounds<Pixels>) {
    path.move_to(bounds.top_center());
    path.line_to(bounds.right_center());
    path.line_to(bounds.bottom_center());
    path.line_to(bounds.left_center());
    path.close();
}

pub(super) fn paint_paused_arrow(
    look: Option<BreakpointLook>,
    row_bounds: Bounds<Pixels>,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &mut App,
    row: usize,
) {
    let colors = &a.theme.color;
    let scales = &a.scales;
    // A ring has the paused-line fill behind its center. A solid disc needs
    // the contrasting ink instead.
    let solid = matches!(look, Some(BreakpointLook::Solid | BreakpointLook::Muted));
    let ink = if solid {
        colors.breakpoint_paused_arrow
    } else {
        colors.text_primary
    };
    let diameter = if look.is_some() {
        scales.metric.gutter_breakpoint_size
    } else {
        scales.metric.icon_sm
    };
    let glyph = length(diameter)
        .min(row_bounds.size.width)
        .min(row_bounds.size.height);
    let bounds = Bounds::new(
        row_bounds.center() - point(glyph / 2., glyph / 2.),
        size(glyph, glyph),
    );
    if let Err(error) = window.paint_svg(
        bounds,
        "icons/arrow-right.svg".into(),
        Some(include_bytes!("../../assets/icons/arrow-right.svg")),
        Default::default(),
        color(ink),
        cx,
    ) {
        log::error!("could not paint the paused-line arrow: {error}");
        return;
    }
    #[cfg(test)]
    crate::breakpoint_gutter_tests::observe_paused_arrow(row, bounds);
    #[cfg(not(test))]
    let _ = row;
}

impl Foundation {
    pub(crate) fn breakpoint_geometry(
        &self,
        row: usize,
        window: &Window,
        cx: &App,
    ) -> Option<(Bounds<Pixels>, f32)> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (caret, area) = self.caret_anchor_rect(buffer.line_to_byte(row), window, cx)?;
        let a = cx.global::<ThemeAdapter>();
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        let lanes = self.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
        let disc = disc_bounds(
            numbers_bounds(length(area.x), length(caret.y), caret.height, &lanes),
            a,
        );
        Some((disc, area.x + lanes.width))
    }

    pub(crate) fn edit_caret_breakpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.commit_composition();
        if let Some(row) = self.breakpoint_caret_row() {
            self.open_breakpoint_popover(row, false, window, cx);
        }
    }

    pub(super) fn edit_breakpoint_press_at(
        &mut self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.commit_composition();
        if let Some(row) = self.breakpoint_row_at(press, bounds, false, window, cx) {
            self.open_breakpoint_popover(row, shift, window, cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn can_toggle_breakpoint(&self) -> bool {
        self.documents
            .active()
            .is_some_and(Document::supports_breakpoints)
    }

    pub(super) fn supports_logpoint_gesture(&self) -> bool {
        // Plain breakpoint toggles accept any saved source. The Shift gesture
        // only claims line numbers in files the Node debugger can execute.
        self.documents
            .active()
            .and_then(|doc| tempest_syntax::language_for_path(&doc.path))
            .is_some_and(|language| matches!(language.id, "javascript" | "typescript" | "tsx"))
    }

    pub(crate) fn breakpoint_at_caret(&self) -> bool {
        let Some(row) = self.breakpoint_caret_row() else {
            return false;
        };
        self.documents
            .active()
            .is_some_and(|doc| doc.breakpoints.at(row).is_some())
    }

    fn breakpoint_caret_row(&self) -> Option<usize> {
        let doc = self
            .documents
            .active()
            .filter(|doc| doc.supports_breakpoints())?;
        let buffer = doc.buffer.as_ref()?;
        Some(buffer.byte_to_line(doc.selections.selections[0].head))
    }

    pub(crate) fn toggle_breakpoint_at(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(lines) = self.line_breakpoints_mut(row) {
            lines.toggle(row);
            cx.notify();
        }
    }

    pub(crate) fn toggle_breakpoint_enabled_at(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(lines) = self.line_breakpoints_mut(row) {
            lines.toggle_enabled(row);
            cx.notify();
        }
    }

    fn line_breakpoints_mut(&mut self, row: usize) -> Option<&mut Lines> {
        let id = self.documents.active?;
        let doc = self
            .documents
            .get_mut(id)
            .filter(|doc| doc.supports_breakpoints())?;
        (row < doc.buffer.as_ref()?.line_count()).then_some(&mut doc.breakpoints)
    }

    pub(crate) fn toggle_caret_breakpoint(
        &mut self,
        enabled_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.commit_composition();
        if let Some(row) = self.breakpoint_caret_row() {
            self.toggle_breakpoint_for_press(row, enabled_only, cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn toggle_breakpoint_for_press(
        &mut self,
        row: usize,
        enabled_only: bool,
        cx: &mut Context<Self>,
    ) {
        if enabled_only {
            self.toggle_breakpoint_enabled_at(row, cx);
        } else {
            self.toggle_breakpoint_at(row, cx);
        }
    }

    pub(super) fn breakpoint_press_at(
        &mut self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        enabled_only: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.input.drag = None;
        self.input.drag_additive = false;
        if let Some(row) = self.breakpoint_row_at(press, bounds, enabled_only, window, cx) {
            self.toggle_breakpoint_for_press(row, enabled_only, cx);
        }
    }

    fn breakpoint_row_at(
        &self,
        press: Point<Pixels>,
        bounds: Bounds<Pixels>,
        enabled_only: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<usize> {
        let doc = self
            .documents
            .active()
            .filter(|doc| doc.supports_breakpoints())?;
        let buffer = doc.buffer.as_ref()?;
        let map = self.visible_display_map(None)?;
        let a = cx.global::<ThemeAdapter>();
        let cell =
            f32::from(shape("0".into(), color(a.theme.color.text_primary), a, window).width());
        let lanes = self.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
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
        let line = a.scales.typography.code_md.line;
        let y = f32::from(press.y - bounds.origin.y) - a.scales.space.step_1 + viewport.y;
        if y < 0. || y >= map.display_rows(buffer.line_count()) as f32 * line {
            return None;
        }
        let display = (y / line).floor() as usize;
        let row = map.to_buffer(display);
        let has_change = !enabled_only
            && changes::row_change(
                &doc.changes,
                row,
                map.header(row).map(|_| map.to_buffer(display + 1)),
            )
            .is_some();
        let x = f32::from(press.x - bounds.origin.x);
        let row_top =
            bounds.origin.y + length(a.scales.space.step_1 + display as f32 * line - viewport.y);
        let hits_disc = doc.breakpoints.at(row).is_some()
            && disc_bounds(numbers_bounds(bounds.origin.x, row_top, line, &lanes), a)
                .contains(&press);
        (hits_disc || lanes.hits(has_change).breakpoint.contains(&x)).then_some(row)
    }

    /// Enabled, one-based rows for the current project's open and closed sources.
    pub fn breakpoint_sources(&self) -> Vec<(PathBuf, Vec<u32>)> {
        self.collect_breakpoint_sources(Lines::enabled_lines)
    }

    pub(crate) fn breakpoint_requests(&self) -> Vec<(PathBuf, Vec<SourceBreakpoint>)> {
        self.collect_breakpoint_sources(|lines| lines.requests().collect())
    }

    pub(crate) fn breakpoint_source_rows(&self) -> Vec<(PathBuf, BreakpointRequests)> {
        self.collect_breakpoint_sources(|lines| lines.enabled_requests().collect())
    }

    fn collect_breakpoint_sources<T>(
        &self,
        rows: impl Fn(&Lines) -> Vec<T>,
    ) -> Vec<(PathBuf, Vec<T>)> {
        let mut sources: Vec<_> = self
            .project_breakpoint_lines()
            .filter_map(|(path, lines)| {
                let rows = rows(lines);
                (!rows.is_empty()).then(|| (path.to_owned(), rows))
            })
            .collect();
        sources.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        sources
    }

    pub(crate) fn project_breakpoint_lines(&self) -> impl Iterator<Item = (&Path, &Lines)> {
        let root = self
            .canonical_file_operation_root
            .as_deref()
            .or(self.project_root.as_deref());
        let open = self
            .documents
            .tabs
            .iter()
            .filter(|doc| doc.supports_breakpoints())
            .filter_map(|doc| Some((doc.key()?.path(), &doc.breakpoints)));
        open.chain(self.documents.breakpoints.parked())
            .filter(move |(path, _)| root.is_some_and(|root| path.starts_with(root)))
    }
}
