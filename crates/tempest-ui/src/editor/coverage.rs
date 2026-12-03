use crate::{
    foundation::Foundation,
    state::{documents::Document, editor::GutterLanes, menu::Row, tooltip::Rect},
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Bounds, Context, Pixels, Window, fill, point, size};
use tempest_test::{FileCoverage, LineState};

pub(super) fn lane_bounds(
    left: Pixels,
    top: Pixels,
    line_height: f32,
    lanes: &GutterLanes,
) -> Bounds<Pixels> {
    Bounds::new(
        point(left + length(lanes.coverage.start), top),
        size(
            length(lanes.coverage.end - lanes.coverage.start),
            length(line_height),
        ),
    )
}

pub(super) fn paint(
    state: LineState,
    bounds: Bounds<Pixels>,
    row: usize,
    a: &ThemeAdapter,
    window: &mut Window,
) {
    let colors = &a.theme.color;
    let color = color(match state {
        LineState::Covered => colors.coverage_covered,
        LineState::Partial => colors.coverage_partial,
        LineState::Uncovered => colors.coverage_uncovered,
    });
    window.paint_quad(fill(bounds, color));

    #[cfg(test)]
    crate::coverage_gutter_tests::observe_mark(row, state, bounds, color);
    #[cfg(not(test))]
    let _ = row;
}

impl Foundation {
    pub(super) fn coverage_lane_width(&self, doc: &Document, a: &ThemeAdapter) -> f32 {
        // Keep the text origin stable when editing invalidates the marks.
        if !doc.is_diff()
            && doc.merge().is_none()
            && doc
                .key()
                .is_some_and(|key| self.tests.state.coverage.files.contains_key(key.path()))
        {
            a.scales.metric.coverage_lane_width
        } else {
            0.
        }
    }

    pub(super) fn open_coverage_mark(
        &mut self,
        row: usize,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(label) = self
            .documents
            .active()
            .and_then(|doc| self.coverage_marks(doc))
            .and_then(|entry| {
                mark_label(&entry.coverage, u32::try_from(row).ok()?.checked_add(1)?)
            })
        else {
            return;
        };
        let mut row = Row::choice(label, 0);
        row.enabled = false;
        self.open_choice_menu(
            vec![row],
            Rect {
                x: bounds.left().into(),
                y: bounds.top().into(),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
            },
            cx,
        );
    }
}

fn mark_label(coverage: &FileCoverage, line: u32) -> Option<String> {
    let label = match coverage.line_state(line)? {
        LineState::Uncovered => "Not covered".into(),
        LineState::Covered => {
            if let Ok(index) = coverage.lines.binary_search_by_key(&line, |hit| hit.line) {
                let hits = coverage.lines[index].hits;
                let unit = if hits == 1 { "hit" } else { "hits" };
                return Some(format!("Covered · {hits} {unit}"));
            }
            branch_label(coverage, line, "Covered")
        }
        LineState::Partial => branch_label(coverage, line, "Partial"),
    };
    Some(label)
}

fn branch_label(coverage: &FileCoverage, line: u32, label: &str) -> String {
    let start = coverage
        .branches
        .partition_point(|branch| branch.line < line);
    let mut total = 0;
    let mut taken = 0;
    for branch in coverage.branches[start..]
        .iter()
        .take_while(|branch| branch.line == line)
    {
        total += 1;
        taken += usize::from(branch.hits.is_some_and(|hits| hits > 0));
    }
    format!("{label} · {taken} of {total} branches")
}
