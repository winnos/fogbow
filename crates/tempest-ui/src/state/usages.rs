//! Document-owned marks and the passive request decision, independent of GPUI.
use super::requests::{Current, Slot};
use std::{ops::Range, sync::Arc, time::Duration};
use tempest_lsp::highlight::Kind;
use tempest_text::{AppliedTransaction, Buffer};

#[derive(Default, Clone)]
pub struct Usages {
    pub ranges: Arc<Vec<(Range<usize>, Kind)>>,
    pub ends: Arc<Vec<usize>>,
    pub version: u64,
    pub answered: u64,
}
impl Usages {
    pub const LIMIT: usize = 20_000;
    pub fn clear(&mut self) {
        self.ranges = Arc::default();
        self.ends = Arc::default();
    }
    pub fn replace(&mut self, ranges: Vec<(Range<usize>, Kind)>) {
        // A maximum-end tree lets paint skip expired ranges even when an early
        // long range contains many short ones. It is rebuilt only on changes.
        let size = ranges.len().next_power_of_two();
        let mut ends = vec![0; size * 2];
        for (i, (range, _)) in ranges.iter().enumerate() {
            ends[size + i] = range.end;
        }
        for i in (1..size).rev() {
            ends[i] = ends[i * 2].max(ends[i * 2 + 1]);
        }
        self.ends = Arc::new(ends);
        self.ranges = Arc::new(ranges);
    }
    pub fn intersecting(&self, bytes: Range<usize>) -> Vec<(Range<usize>, Kind)> {
        let last = self.ranges.partition_point(|(r, _)| r.start < bytes.end);
        let mut visible = Vec::new();
        if last == 0 {
            return visible;
        }
        let size = self.ends.len() / 2;
        let mut pending = vec![(1, 0, size)];
        while let Some((node, first, end)) = pending.pop() {
            if first >= last || self.ends[node] <= bytes.start {
                continue;
            }
            if end - first == 1 {
                #[cfg(test)]
                TREE_VISITS.with(|n| n.set(n.get() + 1));
                visible.push(self.ranges[first].clone());
            } else {
                let middle = (first + end) / 2;
                pending.push((node * 2 + 1, middle, end));
                pending.push((node * 2, first, middle));
            }
        }
        visible
    }
    pub fn contains(&self, byte: usize) -> bool {
        self.ranges
            .iter()
            .take_while(|(r, _)| r.start <= byte)
            .any(|(r, _)| byte <= r.end)
    }
    pub fn edited(&mut self, records: &[AppliedTransaction], version: u64) {
        self.version = version;
        if self.ranges.is_empty() {
            return;
        }
        for record in records.iter().filter(|r| !r.edits.is_empty()) {
            let mut delta = 0isize;
            let edits = record
                .edits
                .iter()
                .map(|edit| {
                    let old = edit.old_range.start.checked_add_signed(-delta).unwrap()
                        ..edit.old_range.end.checked_add_signed(-delta).unwrap();
                    delta = edit.new_range.end as isize - old.end as isize;
                    (old, delta)
                })
                .collect::<Vec<_>>();
            self.replace(
                self.ranges
                    .iter()
                    .filter_map(|(range, kind)| {
                        #[cfg(test)]
                        MARK_VISITS.with(|n| n.set(n.get() + 1));
                        // The end offsets are ordered in a transaction, even when marks overlap.
                        let before = edits.partition_point(|(old, _)| {
                            old.end < range.start || (!old.is_empty() && old.end == range.start)
                        });
                        if edits.get(before).is_some_and(|(old, _)| {
                            if old.is_empty() {
                                old.start <= range.end
                            } else {
                                old.start < range.end
                            }
                        }) {
                            return None;
                        }
                        let delta = before.checked_sub(1).map_or(0, |i| edits[i].1);
                        Some((
                            range.start.checked_add_signed(delta).unwrap()
                                ..range.end.checked_add_signed(delta).unwrap(),
                            *kind,
                        ))
                    })
                    .collect(),
            );
        }
    }
}
#[cfg(test)]
thread_local! { pub(crate) static MARK_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
thread_local! { pub(crate) static TREE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[derive(Default)]
pub struct Controller {
    pub slot: Slot,
    pub seen: Option<Current>,
    pub due: Option<Duration>,
    pub requests: u64,
}
impl Controller {
    pub fn changed(&self, current: &Current) -> bool {
        self.seen.as_ref().is_none_or(|seen| {
            seen.session != current.session
                || seen.generation != current.generation
                || seen.document != current.document
                || seen.version != current.version
                || seen.anchor != current.anchor
        })
    }
    pub fn cancel(&mut self) {
        self.slot.cancel();
        self.seen = None;
        self.due = None;
    }
}
/// The conversion runs on a background snapshot, before publishing shared marks.
pub fn round_ranges(buffer: &Buffer, ranges: &mut [(Range<usize>, Kind)]) {
    for (range, _) in ranges {
        while !super::input::grapheme_boundary(buffer, range.start) {
            range.start -= 1;
        }
        while !super::input::grapheme_boundary(buffer, range.end) {
            range.end += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{Change, SelectionSet, Transaction};
    #[test]
    fn editing_without_marks_keeps_the_shared_empty_ranges() {
        let mut buffer = Buffer::new("abc");
        let mut selections = SelectionSet::caret(0);
        let record = Transaction::new(
            vec![Change::new(0..0, "x")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        let mut marks = Usages::default();
        let empty = marks.ranges.clone();
        marks.edited(&[record], 2);
        assert_eq!(marks.version, 2);
        assert_eq!(marks.answered, 0);
        assert!(
            Arc::ptr_eq(&empty, &marks.ranges),
            "editing without marks allocated a new range list"
        );
    }
    #[test]
    fn simultaneous_edits_shift_overlapping_marks_in_common_coordinates() {
        let mut buffer = Buffer::new("x foo foo foo");
        let mut selections = SelectionSet::caret(0);
        let mut marks = Usages {
            ranges: Arc::new(vec![
                (2..5, Kind::Read),
                (6..9, Kind::Read),
                (6..13, Kind::Text),
                (10..13, Kind::Write),
            ]),
            version: 1,
            answered: 1,
            ..Default::default()
        };
        let record = Transaction::new(
            vec![Change::new(0..1, "xx"), Change::new(3..4, "")],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        marks.edited(&[record], 2);
        assert_eq!(
            *marks.ranges,
            vec![
                (6..9, Kind::Read),
                (6..13, Kind::Text),
                (10..13, Kind::Write)
            ]
        );
        assert_eq!((marks.version, marks.answered), (2, 1));
    }
}
