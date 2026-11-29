//! Problem navigation and derived per-document display data.
use super::{
    diagnostics::{Diagnostic, Diagnostics, Severity},
    documents::DocumentId,
    folds::DisplayMap,
    wrap::{Affinity, WrapKey, WrapMap},
};
use tempest_text::Buffer;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub y: f32,
    pub severity: Severity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
}

#[derive(PartialEq)]
struct MarksKey {
    document: DocumentId,
    diagnostics: u64,
    frame: (u64, u64, u64),
    lines: usize,
    height: u32,
    wrap: Option<(super::editor_groups::GroupId, WrapKey)>,
}

#[derive(Default)]
pub struct Cache {
    counts_key: Option<(DocumentId, u64)>,
    counts: Counts,
    marks_key: Option<MarksKey>,
    marks: Vec<Mark>,
    #[cfg(test)]
    pub counts_computations: usize,
    #[cfg(test)]
    pub marks_computations: usize,
    #[cfg(test)]
    pub mark_steps: usize,
}
impl Cache {
    pub fn marks(
        &mut self,
        document: DocumentId,
        diagnostics: &Diagnostics,
        buffer: &Buffer,
        height: f32,
        mark_height: f32,
    ) -> &[Mark] {
        self.display_marks(
            document,
            diagnostics,
            buffer,
            &DisplayMap::default(),
            (0, 0, 0),
            height,
            mark_height,
        )
    }

    /// The frame key contains the text, composition and effective fold revisions.
    pub(crate) fn display_marks(
        &mut self,
        document: DocumentId,
        diagnostics: &Diagnostics,
        buffer: &Buffer,
        map: &DisplayMap,
        frame: (u64, u64, u64),
        height: f32,
        mark_height: f32,
    ) -> &[Mark] {
        let lines = map.display_rows(buffer.line_count());
        self.projected_marks(
            document,
            diagnostics,
            frame,
            lines,
            height,
            mark_height,
            None,
            |byte| map.to_display(buffer.byte_to_line(byte)),
        )
    }

    pub(crate) fn wrap_marks(
        &mut self,
        document: DocumentId,
        diagnostics: &Diagnostics,
        buffer: &Buffer,
        map: &WrapMap,
        frame: (u64, u64, u64),
        pane: super::editor_groups::GroupId,
        height: f32,
        mark_height: f32,
    ) -> &[Mark] {
        self.projected_marks(
            document,
            diagnostics,
            frame,
            map.display_rows(),
            height,
            mark_height,
            Some((pane, map.key())),
            |byte| {
                let row = map.locate(buffer, byte, Affinity::Downstream);
                if row.line == buffer.byte_to_line(byte) {
                    row.display
                } else {
                    // Hidden diagnostics share the last row of the header's pill.
                    let header_end = buffer.line_to_byte(row.line + 1) - 1;
                    map.locate(buffer, header_end, Affinity::Downstream).display
                }
            },
        )
    }

    fn projected_marks(
        &mut self,
        document: DocumentId,
        diagnostics: &Diagnostics,
        frame: (u64, u64, u64),
        lines: usize,
        height: f32,
        mark_height: f32,
        wrap: Option<(super::editor_groups::GroupId, WrapKey)>,
        display: impl Fn(usize) -> usize,
    ) -> &[Mark] {
        let key = MarksKey {
            document,
            diagnostics: diagnostics.revision,
            frame,
            lines,
            height: height.to_bits(),
            wrap,
        };
        if self.marks_key.as_ref() != Some(&key) {
            #[cfg(test)]
            {
                self.marks_computations += 1;
            }
            let mut rows = std::collections::BTreeMap::<usize, Severity>::new();
            if height >= mark_height && height > 0. {
                let last_row = (height - mark_height).floor() as usize;
                for d in diagnostics
                    .entries
                    .iter()
                    .filter(|d| d.severity != Severity::Hint)
                {
                    let start = display(d.range.start);
                    let end = display(d.range.end.saturating_sub(1).max(d.range.start));
                    let row = |line: usize| {
                        ((line as f32 / lines as f32 * height).floor() as usize).min(last_row)
                    };
                    let mut mark = |row: usize| {
                        #[cfg(test)]
                        {
                            self.mark_steps += 1;
                        }
                        rows.entry(row)
                            .and_modify(|severity| *severity = (*severity).min(d.severity))
                            .or_insert(d.severity);
                    };
                    // With at least one line per pixel row, consecutive lines never skip a
                    // row, so the covered rows are visited directly and the work is bounded
                    // by the lane height instead of the problem's line span.
                    if lines as f32 >= height {
                        (row(start)..=row(end)).for_each(&mut mark);
                    } else {
                        (start..=end).map(row).for_each(&mut mark);
                    }
                }
            }
            self.marks = rows
                .into_iter()
                .map(|(row, severity)| Mark {
                    y: row as f32,
                    severity,
                })
                .collect();
            self.marks_key = Some(key);
        }
        &self.marks
    }

    pub fn counts(&mut self, document: DocumentId, diagnostics: &Diagnostics) -> Counts {
        let key = (document, diagnostics.revision);
        if self.counts_key != Some(key) {
            #[cfg(test)]
            {
                self.counts_computations += 1;
            }
            self.counts = Counts::default();
            for d in diagnostics.entries.iter() {
                match d.severity {
                    Severity::Error => self.counts.errors += 1,
                    Severity::Warning => self.counts.warnings += 1,
                    _ => (),
                }
            }
            self.counts_key = Some(key);
        }
        self.counts
    }
}

/// Steps to the next or previous problem of the highest severity present. Stops are compared
/// at their `landing` positions, so problems that land on one caret position are one stop.
pub fn step(
    entries: &[Diagnostic],
    caret: usize,
    previous: bool,
    landing: impl Fn(usize) -> usize,
) -> Option<&Diagnostic> {
    let severity = entries.iter().map(|d| d.severity).min()?;
    let mut stops: Vec<_> = entries
        .iter()
        .filter(|d| d.severity == severity)
        .map(|d| (landing(d.range.start), d))
        .collect();
    stops.sort_by_key(|(at, d)| (*at, d.range.start));
    stops.dedup_by_key(|(at, _)| *at);
    if previous {
        let pivot = stops
            .iter()
            .find(|(at, d)| *at == caret || d.range.contains(&caret))
            .map_or(caret, |(at, _)| *at);
        stops
            .iter()
            .rev()
            .find(|(at, _)| *at < pivot)
            .or_else(|| stops.last())
            .map(|(_, d)| *d)
    } else {
        stops
            .iter()
            .find(|(at, _)| *at > caret)
            .or_else(|| stops.first())
            .map(|(_, d)| *d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::diagnostics::{Diagnostics, Severity};
    use tempest_lsp::{
        diagnostics::Batch,
        lifecycle::{Encoding, ServerId},
    };
    use tempest_text::Buffer;

    fn step_at(entries: &[Diagnostic], caret: usize, previous: bool) -> Option<&Diagnostic> {
        step(entries, caret, previous, |byte| byte)
    }
    fn entries(rows: &[(usize, usize, u32)]) -> Diagnostics {
        let mut store = Diagnostics::default();
        store.receive(
            Batch {
                server: ServerId(1),
                uri: "file:///a.ts".into(),
                version: None,
                diagnostics: rows
                    .iter()
                    .map(|(start, end, severity)| {
                        serde_json::from_value(serde_json::json!({
                "range":{"start":{"line":0,"character":start},"end":{"line":0,"character":end}},
                "severity":severity,"message":"problem"}))
                        .unwrap()
                    })
                    .collect(),
            },
            0,
            0,
            &Buffer::new("abcdefghijklmnopqrstuvwxyz"),
            Encoding::Utf8,
        );
        store
    }
    #[test]
    fn next_visits_only_the_highest_severity_present() {
        let store = entries(&[(1, 2, 2), (3, 4, 1), (6, 7, 1), (9, 10, 3)]);
        for (from, to) in [(0, 3), (3, 6), (6, 3)] {
            assert_eq!(
                step_at(&store.entries, from, false).unwrap().range.start,
                to
            );
        }
    }
    #[test]
    fn next_wraps_to_the_first_problem() {
        let store = entries(&[(2, 3, 1), (6, 7, 1)]);
        assert_eq!(step_at(&store.entries, 20, false).unwrap().range.start, 2);
    }
    #[test]
    fn previous_from_inside_a_problem_goes_to_the_one_before() {
        let store = entries(&[(1, 2, 1), (5, 10, 1), (15, 18, 1)]);
        assert_eq!(step_at(&store.entries, 7, true).unwrap().range.start, 1);
        assert_eq!(step_at(&store.entries, 1, true).unwrap().range.start, 15);
    }
    #[test]
    fn a_file_with_only_warnings_steps_through_warnings() {
        let store = entries(&[(1, 2, 2), (5, 6, 2), (9, 10, 3)]);
        assert_eq!(step_at(&store.entries, 1, false).unwrap().range.start, 5);
        assert_eq!(step_at(&store.entries, 5, false).unwrap().range.start, 1);
    }
    #[test]
    fn two_problems_at_one_start_are_one_stop() {
        let store = entries(&[(1, 2, 1), (1, 3, 1), (5, 6, 1)]);
        assert_eq!(step_at(&store.entries, 1, false).unwrap().range.start, 5);
        assert_eq!(step_at(&store.entries, 5, true).unwrap().range.start, 1);
    }
    #[test]
    fn the_order_is_the_derived_severity_order() {
        for values in [vec![4, 3, 2, 1], vec![4, 3, 2], vec![4, 3], vec![4]] {
            let rows: Vec<_> = values
                .iter()
                .enumerate()
                .map(|(i, s)| (i * 2, i * 2 + 1, *s))
                .collect();
            let store = entries(&rows);
            assert_eq!(
                step_at(&store.entries, 0, false).unwrap().severity,
                values
                    .into_iter()
                    .map(|s| Severity::from_protocol(Some(s)))
                    .min()
                    .unwrap()
            );
        }
    }

    fn line_entries(buffer: &Buffer, rows: &[(usize, u32)]) -> Diagnostics {
        let mut store = Diagnostics::default();
        store.receive(
            Batch {
                server: ServerId(1),
                uri: "file:///a.ts".into(),
                version: None,
                diagnostics: rows
                    .iter()
                    .map(|(line, severity)| {
                        serde_json::from_value(serde_json::json!({
                "range":{"start":{"line":line,"character":0},"end":{"line":line,"character":1}},
                "severity":severity,"message":"problem"}))
                        .unwrap()
                    })
                    .collect(),
            },
            0,
            0,
            buffer,
            Encoding::Utf8,
        );
        store
    }
    #[test]
    fn one_mark_per_problem_line_at_its_proportional_height() {
        let buffer = Buffer::new("a\nb\nc\nd");
        let store = line_entries(&buffer, &[(0, 1), (1, 2), (1, 2), (3, 3)]);
        assert_eq!(
            Cache::default().marks(1, &store, &buffer, 100., 3.),
            [
                Mark {
                    y: 0.,
                    severity: Severity::Error
                },
                Mark {
                    y: 25.,
                    severity: Severity::Warning
                },
                Mark {
                    y: 75.,
                    severity: Severity::Info
                }
            ]
        );
    }
    #[test]
    fn the_highest_severity_wins_a_shared_pixel_row() {
        let buffer = Buffer::new(&"a\n".repeat(100));
        let store = line_entries(&buffer, &[(1, 2), (2, 1), (3, 3)]);
        assert_eq!(
            Cache::default().marks(1, &store, &buffer, 10., 3.),
            [Mark {
                y: 0.,
                severity: Severity::Error
            }]
        );
    }
    #[test]
    fn hints_are_not_marked() {
        let buffer = Buffer::new("a\nb");
        let store = line_entries(&buffer, &[(1, 4)]);
        assert!(
            Cache::default()
                .marks(1, &store, &buffer, 100., 3.)
                .is_empty()
        );
    }
    #[test]
    fn marks_are_reused_until_revision_line_count_or_height_change() {
        let buffer = Buffer::new("a\nb\nc\nd");
        let mut store = line_entries(&buffer, &[(1, 1)]);
        let mut cache = Cache::default();
        for _ in 0..100 {
            cache.marks(1, &store, &buffer, 100., 3.);
        }
        assert_eq!(cache.marks_computations, 1);
        store.clear();
        cache.marks(1, &store, &buffer, 100., 3.);
        assert_eq!(cache.marks_computations, 2);
        cache.marks(1, &store, &Buffer::new("a\nb"), 100., 3.);
        assert_eq!(cache.marks_computations, 3);
        cache.marks(1, &store, &Buffer::new("a\nb"), 101., 3.);
        assert_eq!(cache.marks_computations, 4);
        cache.marks(2, &store, &Buffer::new("a\nb"), 101., 3.);
        assert_eq!(cache.marks_computations, 5);
    }
    #[test]
    fn five_thousand_problems_produce_at_most_one_mark_per_pixel_row() {
        let buffer = Buffer::new(&"a\n".repeat(5_000));
        let rows: Vec<_> = (0..5_000).map(|line| (line, 1)).collect();
        let store = line_entries(&buffer, &rows);
        let mut cache = Cache::default();
        let marks = cache.marks(1, &store, &buffer, 700., 3.);
        assert!(marks.len() <= 700);
        assert!(marks.windows(2).all(|pair| pair[0].y < pair[1].y));
        assert_eq!(marks.first().unwrap().y, 0.);
        assert_eq!(marks.last().unwrap().y, 697.);
    }
    #[test]
    fn mark_work_is_bounded_by_the_lane_height_not_the_problem_span() {
        let buffer = Buffer::new(&"a\n".repeat(200_000));
        let mut store = Diagnostics::default();
        store.receive(
            Batch {
                server: ServerId(1),
                uri: "file:///a.ts".into(),
                version: None,
                diagnostics: vec![
                    serde_json::from_value(serde_json::json!({
                "range":{"start":{"line":0,"character":0},"end":{"line":199_999,"character":1}},
                "severity":1,"message":"problem"}))
                    .unwrap(),
                ],
            },
            0,
            0,
            &buffer,
            Encoding::Utf8,
        );
        let mut cache = Cache::default();
        let marks = cache.marks(1, &store, &buffer, 700., 3.).len();
        assert_eq!(marks, 698);
        assert!(cache.mark_steps <= 698, "{} steps", cache.mark_steps);
    }
}
