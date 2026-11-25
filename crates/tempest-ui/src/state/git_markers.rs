use std::{borrow::Cow, ops::Range, path::PathBuf, sync::Arc};

use tempest_diff::{LineKind, diff_lines};
use tempest_text::AppliedTransaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Marker {
    /// Zero-based rows. Deletions have an empty range at their insertion point.
    pub rows: Range<usize>,
    pub kind: ChangeKind,
    pub staged: bool,
}

impl Marker {
    pub fn covers(&self, row: usize) -> bool {
        self.rows.contains(&row) || (self.rows.is_empty() && self.rows.start == row)
    }

    pub(crate) fn touches_hunk(&self, rows: &Range<usize>) -> bool {
        if rows.is_empty() {
            self.rows.start == rows.start
        } else if self.rows.is_empty() {
            rows.contains(&self.rows.start) || rows.end == self.rows.start
        } else {
            self.rows.start < rows.end && rows.start < self.rows.end
        }
    }

    fn display_end(&self) -> usize {
        self.rows.end.max(self.rows.start + 1)
    }
}

#[derive(Default)]
pub(crate) struct Base {
    pub(crate) head: Option<Vec<u8>>,
    pub(crate) index: Option<Vec<u8>>,
    pub(crate) filtered: bool,
}

#[derive(Default)]
pub struct Markers {
    pub(crate) path: Option<PathBuf>,
    pub(crate) base: Option<Arc<Base>>,
    pub(crate) base_epoch: u64,
    pub(crate) generation: u64,
    pub(crate) queued: u64,
    pub(crate) computed: Option<u64>,
    pub(crate) filter_noticed: bool,
    rows: Vec<Marker>,
}

impl Markers {
    pub fn tracked(&self) -> bool {
        self.base
            .as_ref()
            .is_some_and(|base| base.head.is_some() || base.index.is_some())
    }

    pub fn rows(&self) -> &[Marker] {
        &self.rows
    }

    pub fn at_row(&self, row: usize) -> Option<&Marker> {
        let at = self
            .rows
            .partition_point(|marker| marker.display_end() <= row);
        self.rows.get(at).filter(|marker| marker.covers(row))
    }

    pub fn hidden_in(&self, range: Range<usize>) -> impl Iterator<Item = &Marker> {
        let start = self
            .rows
            .partition_point(|marker| marker.display_end() <= range.start);
        self.rows[start..]
            .iter()
            .take_while(move |marker| !range.is_empty() && marker.rows.start < range.end)
    }

    pub(crate) fn publish(&mut self, generation: u64, rows: Vec<Marker>) -> bool {
        if self.generation != generation {
            return false;
        }
        self.rows = rows;
        self.computed = Some(generation);
        true
    }

    pub(crate) fn preview(&self, record: &AppliedTransaction) -> Option<Self> {
        if self.rows.is_empty()
            || record.edits.iter().all(|edit| {
                edit.start_position.row == edit.old_end_position.row
                    && edit.start_position.row == edit.new_end_position.row
            })
        {
            return None;
        }
        let mut preview = Self {
            rows: self.rows.clone(),
            ..Self::default()
        };
        preview.edited(std::slice::from_ref(record));
        Some(preview)
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        for edit in records.iter().flat_map(|record| &record.edits) {
            self.generation += 1;
            if edit.start_position.row == edit.old_end_position.row
                && edit.start_position.row == edit.new_end_position.row
            {
                continue;
            }
            let old_end = edit.old_end_position.row;
            let new_end = edit.new_end_position.row;
            let start = edit.start_position.row;
            let first = self
                .rows
                .partition_point(|marker| marker.display_end() <= start);
            for marker in &mut self.rows[first..] {
                let shift = |row: usize| {
                    if row >= old_end {
                        new_end + (row - old_end)
                    } else {
                        row.min(new_end)
                    }
                };
                if marker.rows.is_empty() {
                    marker.rows = shift(marker.rows.start)..shift(marker.rows.start);
                } else {
                    if marker.rows.start > start || edit.start_position.column == 0 {
                        marker.rows.start = shift(marker.rows.start);
                    }
                    marker.rows.end = shift(marker.rows.end).max(marker.rows.start + 1);
                }
            }
        }
    }
}

pub fn classify(head: Option<&[u8]>, index: Option<&[u8]>, buffer: &[u8]) -> Vec<Marker> {
    if head.is_none() && index.is_none()
        || [head, index, Some(buffer)]
            .into_iter()
            .flatten()
            .any(|bytes| bytes.contains(&0))
    {
        return Vec::new();
    }
    let head = normalize_crlf(head.unwrap_or_default());
    let buffer = normalize_crlf(buffer);
    let index = index.map(normalize_crlf);
    let mut rows = runs(&head, &buffer);
    if let Some(index) = index {
        let unstaged = if index == head {
            return rows;
        } else {
            runs(&index, &buffer)
        };
        let mut cursor = 0;
        for marker in &mut rows {
            while unstaged.get(cursor).is_some_and(|change| {
                change.rows.end < marker.rows.start
                    || (change.rows.end == marker.rows.start && !change.rows.is_empty())
            }) {
                cursor += 1;
            }
            marker.staged = !unstaged
                .get(cursor)
                .is_some_and(|change| overlaps(&marker.rows, &change.rows));
        }
    }
    rows
}

fn overlaps(left: &Range<usize>, right: &Range<usize>) -> bool {
    if left.is_empty() {
        right.contains(&left.start) || (right.is_empty() && left.start == right.start)
    } else if right.is_empty() {
        left.contains(&right.start) || left.end == right.start
    } else {
        left.start < right.end && right.start < left.end
    }
}

pub(crate) fn normalize_crlf(bytes: &[u8]) -> Cow<'_, [u8]> {
    if !bytes.windows(2).any(|pair| pair == b"\r\n") {
        return Cow::Borrowed(bytes);
    }
    let mut normalized = Vec::with_capacity(bytes.len());
    for (i, &byte) in bytes.iter().enumerate() {
        if byte != b'\r' || bytes.get(i + 1) != Some(&b'\n') {
            normalized.push(byte);
        }
    }
    Cow::Owned(normalized)
}

fn runs(base: &[u8], buffer: &[u8]) -> Vec<Marker> {
    if base == buffer {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for hunk in diff_lines(base, buffer) {
        let mut row = hunk.new_start as usize - usize::from(hunk.new_lines != 0);
        for group in hunk.lines.split(|line| line.kind == LineKind::Context) {
            let added = group
                .iter()
                .filter(|line| line.kind == LineKind::Added)
                .count();
            if !group.is_empty() {
                let kind = match added {
                    0 => ChangeKind::Deleted,
                    n if n == group.len() => ChangeKind::Added,
                    _ => ChangeKind::Modified,
                };
                rows.push(Marker {
                    rows: row..row + added,
                    kind,
                    staged: false,
                });
            }
            row += added + 1;
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{Buffer, Change, SelectionSet, Transaction};

    fn marker(rows: Range<usize>, kind: ChangeKind, staged: bool) -> Marker {
        Marker { rows, kind, staged }
    }

    #[test]
    fn added_modified_and_deleted_runs_are_classified() {
        let head = b"same\nold\nseparator\ndelete\nend\n";
        let buffer = b"insert\nsame\nnew\nseparator\nend\n";
        assert_eq!(
            classify(Some(head), Some(head), buffer),
            [
                marker(0..1, ChangeKind::Added, false),
                marker(2..3, ChangeKind::Modified, false),
                marker(4..4, ChangeKind::Deleted, false),
            ]
        );
    }

    #[test]
    fn a_deletion_at_the_end_of_file_keeps_a_marker() {
        assert_eq!(
            classify(Some(b"keep\ndelete"), None, b"keep\n"),
            [marker(1..1, ChangeKind::Deleted, false),]
        );
        assert_eq!(
            classify(Some(b"delete"), None, b""),
            [marker(0..0, ChangeKind::Deleted, false),]
        );
    }

    #[test]
    fn a_run_matching_the_index_is_hollow() {
        let head = b"old\nseparator\ndelete\nend\n";
        let index = b"staged\nseparator\nend\n";
        let buffer = b"staged\nseparator\nrestored\nend\n";
        assert_eq!(
            classify(Some(head), Some(index), buffer),
            [
                marker(0..1, ChangeKind::Modified, true),
                marker(2..3, ChangeKind::Modified, false),
            ]
        );
        assert_eq!(
            classify(Some(head), Some(index), index),
            [
                marker(0..1, ChangeKind::Modified, true),
                marker(2..2, ChangeKind::Deleted, true),
            ]
        );
    }

    #[test]
    fn a_partly_staged_run_is_solid() {
        assert_eq!(
            classify(
                Some(b"old one\nold two\n"),
                Some(b"new one\nold two\n"),
                b"new one\nnew two\n"
            ),
            [marker(0..2, ChangeKind::Modified, false),]
        );
    }

    #[test]
    fn an_untracked_file_has_no_markers() {
        assert!(classify(None, None, b"untracked").is_empty());
    }

    #[test]
    fn a_new_staged_file_is_all_added() {
        assert_eq!(
            classify(None, Some(b"new\nfile"), b"new\nfile"),
            [marker(0..2, ChangeKind::Added, true),]
        );
    }

    fn edited(text: &str, range: Range<usize>, replacement: &str) -> AppliedTransaction {
        let mut buffer = Buffer::new(text);
        let mut selections = SelectionSet::caret(0);
        Transaction::new(
            vec![Change::new(range, replacement)],
            selections.clone(),
            selections.clone(),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap()
    }

    #[test]
    fn markers_shift_with_an_insert_above() {
        let mut markers = Markers {
            rows: vec![
                marker(1..2, ChangeKind::Modified, true),
                marker(2..2, ChangeKind::Deleted, false),
            ],
            ..Markers::default()
        };
        markers.edited(&[edited("a\nb\nc", 0..0, "new\n")]);
        assert_eq!(
            markers.at_row(2),
            Some(&marker(2..3, ChangeKind::Modified, true))
        );
        assert_eq!(
            markers.at_row(3),
            Some(&marker(3..3, ChangeKind::Deleted, false))
        );
        assert!(markers.at_row(1).is_none());
    }

    #[test]
    fn an_edit_inside_a_marker_keeps_it_until_the_recompute() {
        let mut markers = Markers {
            rows: vec![marker(1..2, ChangeKind::Modified, false)],
            ..Markers::default()
        };
        markers.edited(&[edited("a\nold\nc", 3..3, "\n")]);
        assert_eq!(markers.rows(), [marker(1..3, ChangeKind::Modified, false)]);
    }

    #[test]
    fn crlf_and_a_missing_final_newline() {
        let head = b"first\r\nold";
        let index = b"first\nnew";
        assert_eq!(
            classify(Some(head), Some(index), b"first\nnew"),
            [marker(1..2, ChangeKind::Modified, true),]
        );
        assert_eq!(
            classify(Some(head), Some(index), b"first\r\nnew\r\n"),
            [marker(1..2, ChangeKind::Modified, false),]
        );
    }

    #[test]
    fn a_stale_generation_is_ignored() {
        let mut markers = Markers::default();
        markers.edited(&[edited("old", 0..0, "new ")]);
        assert!(!markers.publish(0, vec![marker(1..2, ChangeKind::Added, false)]));
        assert!(markers.rows().is_empty());
        assert!(markers.publish(1, vec![marker(0..1, ChangeKind::Modified, false)]));
    }
}
