//! Problem navigation and derived per-document display data.
use super::{
    diagnostics::{Diagnostic, Diagnostics, Severity},
    documents::DocumentId,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
}
#[derive(Default)]
pub struct Cache {
    counts_key: Option<(DocumentId, u64)>,
    counts: Counts,
    #[cfg(test)]
    pub counts_computations: usize,
}
impl Cache {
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

pub fn step(entries: &[Diagnostic], caret: usize, previous: bool) -> Option<&Diagnostic> {
    let severity = entries.iter().map(|d| d.severity).min()?;
    let mut stops: Vec<_> = entries.iter().filter(|d| d.severity == severity).collect();
    stops.sort_by_key(|d| d.range.start);
    stops.dedup_by_key(|d| d.range.start);
    if previous {
        let pivot = stops
            .iter()
            .find(|d| d.range.contains(&caret))
            .map_or(caret, |d| d.range.start);
        stops
            .iter()
            .rev()
            .find(|d| d.range.start < pivot)
            .or_else(|| stops.last())
            .copied()
    } else {
        stops
            .iter()
            .find(|d| d.range.start > caret)
            .or_else(|| stops.first())
            .copied()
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
            assert_eq!(step(&store.entries, from, false).unwrap().range.start, to);
        }
    }
    #[test]
    fn next_wraps_to_the_first_problem() {
        let store = entries(&[(2, 3, 1), (6, 7, 1)]);
        assert_eq!(step(&store.entries, 20, false).unwrap().range.start, 2);
    }
    #[test]
    fn previous_from_inside_a_problem_goes_to_the_one_before() {
        let store = entries(&[(1, 2, 1), (5, 10, 1), (15, 18, 1)]);
        assert_eq!(step(&store.entries, 7, true).unwrap().range.start, 1);
        assert_eq!(step(&store.entries, 1, true).unwrap().range.start, 15);
    }
    #[test]
    fn a_file_with_only_warnings_steps_through_warnings() {
        let store = entries(&[(1, 2, 2), (5, 6, 2), (9, 10, 3)]);
        assert_eq!(step(&store.entries, 1, false).unwrap().range.start, 5);
        assert_eq!(step(&store.entries, 5, false).unwrap().range.start, 1);
    }
    #[test]
    fn two_problems_at_one_start_are_one_stop() {
        let store = entries(&[(1, 2, 1), (1, 3, 1), (5, 6, 1)]);
        assert_eq!(step(&store.entries, 1, false).unwrap().range.start, 5);
        assert_eq!(step(&store.entries, 5, true).unwrap().range.start, 1);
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
                step(&store.entries, 0, false).unwrap().severity,
                values
                    .into_iter()
                    .map(|s| Severity::from_protocol(Some(s)))
                    .min()
                    .unwrap()
            );
        }
    }
}
