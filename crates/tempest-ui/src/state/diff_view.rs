//! Line alignment and navigation shared by Git diff surfaces.

use tempest_diff::{Hunk, LineKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowKind {
    Context,
    Added,
    Removed,
    Modified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    /// Zero-based line index on each side. A missing side is a filler.
    pub left: Option<u32>,
    pub right: Option<u32>,
    pub kind: RowKind,
}

impl Row {
    fn context(left: u32, right: u32) -> Self {
        Self {
            left: Some(left),
            right: Some(right),
            kind: RowKind::Context,
        }
    }
}

fn start(line: u32, count: u32) -> u32 {
    line - u32::from(count != 0)
}

pub fn side_by_side(old_lines: u32, new_lines: u32, hunks: &[Hunk]) -> Vec<Row> {
    let mut rows = Vec::with_capacity(old_lines.max(new_lines) as usize);
    let (mut left, mut right) = (0, 0);
    for hunk in hunks {
        let old_start = start(hunk.old_start, hunk.old_lines);
        let new_start = start(hunk.new_start, hunk.new_lines);
        debug_assert_eq!(old_start - left, new_start - right);
        rows.extend(
            (left..old_start)
                .zip(right..new_start)
                .map(|(l, r)| Row::context(l, r)),
        );
        (left, right) = (old_start, new_start);

        let mut lines = hunk.lines.iter().peekable();
        while let Some(line) = lines.peek() {
            if line.kind == LineKind::Context {
                rows.push(Row::context(left, right));
                left += 1;
                right += 1;
                lines.next();
                continue;
            }
            let (mut removed, mut added) = (0, 0);
            while let Some(line) = lines.next_if(|line| line.kind != LineKind::Context) {
                match line.kind {
                    LineKind::Removed => removed += 1,
                    LineKind::Added => added += 1,
                    LineKind::Context => unreachable!(),
                }
            }
            for offset in 0..removed.max(added) {
                let (old, new) = (offset < removed, offset < added);
                rows.push(Row {
                    left: old.then_some(left + offset),
                    right: new.then_some(right + offset),
                    kind: match (old, new) {
                        (true, true) => RowKind::Modified,
                        (true, false) => RowKind::Removed,
                        (false, true) => RowKind::Added,
                        (false, false) => unreachable!(),
                    },
                });
            }
            left += removed;
            right += added;
        }
    }
    debug_assert_eq!(old_lines - left, new_lines - right);
    rows.extend(
        (left..old_lines)
            .zip(right..new_lines)
            .map(|(l, r)| Row::context(l, r)),
    );
    rows
}

pub fn unified(rows: &[Row]) -> Vec<Row> {
    let mut result = Vec::with_capacity(rows.len());
    let mut first = 0;
    while let Some(row) = rows.get(first) {
        if row.kind == RowKind::Context {
            result.push(*row);
            first += 1;
            continue;
        }
        let changed = rows[first..]
            .iter()
            .take_while(|row| row.kind != RowKind::Context)
            .count();
        let block = &rows[first..first + changed];
        result.extend(block.iter().filter_map(|row| row.left).map(|line| Row {
            left: Some(line),
            right: None,
            kind: RowKind::Removed,
        }));
        result.extend(block.iter().filter_map(|row| row.right).map(|line| Row {
            left: None,
            right: Some(line),
            kind: RowKind::Added,
        }));
        first += changed;
    }
    result
}

pub fn change_starts(rows: &[Row]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            (row.kind != RowKind::Context
                && (index == 0 || rows[index - 1].kind == RowKind::Context))
                .then_some(index)
        })
        .collect()
}

/// Preserve the first visible source line when switching representations.
pub fn anchor(from: &[Row], to: &[Row], top: usize) -> usize {
    from.get(top)
        .and_then(|row| {
            to.iter().position(|target| {
                row.left.is_some_and(|line| target.left == Some(line))
                    || (row.left.is_none()
                        && row.right.is_some_and(|line| target.right == Some(line)))
            })
        })
        .unwrap_or(0)
}

pub struct HunkRow {
    pub row: Row,
    pub hunk_line: usize,
    pub text: Vec<u8>,
}

pub type HunkRows = Vec<Vec<HunkRow>>;

/// Hunk-only rows in patch order, with the original Git line indices for staging.
pub fn from_hunks(hunks: &[Hunk]) -> HunkRows {
    hunks
        .iter()
        .map(|hunk| {
            let (mut left, mut right) = (
                start(hunk.old_start, hunk.old_lines),
                start(hunk.new_start, hunk.new_lines),
            );
            hunk.lines
                .iter()
                .enumerate()
                .map(|(hunk_line, line)| {
                    let has_left = line.kind != LineKind::Added;
                    let has_right = line.kind != LineKind::Removed;
                    let row = Row {
                        left: has_left.then_some(left),
                        right: has_right.then_some(right),
                        kind: match line.kind {
                            LineKind::Context => RowKind::Context,
                            LineKind::Added => RowKind::Added,
                            LineKind::Removed => RowKind::Removed,
                        },
                    };
                    left += u32::from(has_left);
                    right += u32::from(has_right);
                    HunkRow {
                        row,
                        hunk_line,
                        text: line.content.clone(),
                    }
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(old: &str, new: &str) -> Vec<Row> {
        let count = |text: &str| text.split_inclusive('\n').count() as u32;
        side_by_side(
            count(old),
            count(new),
            &tempest_diff::diff_lines(old.as_bytes(), new.as_bytes()),
        )
    }

    fn removed(line: u32) -> Row {
        Row {
            left: Some(line),
            right: None,
            kind: RowKind::Removed,
        }
    }

    fn added(line: u32) -> Row {
        Row {
            left: None,
            right: Some(line),
            kind: RowKind::Added,
        }
    }

    #[test]
    fn an_insertion_adds_filler_on_the_left() {
        assert_eq!(
            make("a\nc\n", "a\nb\nc\n"),
            [Row::context(0, 0), added(1), Row::context(1, 2)]
        );
    }

    #[test]
    fn a_deletion_adds_filler_on_the_right() {
        assert_eq!(
            make("a\nb\nc\n", "a\nc\n"),
            [Row::context(0, 0), removed(1), Row::context(2, 1)]
        );
    }

    #[test]
    fn a_replacement_with_unequal_counts_pads_the_shorter_side() {
        assert_eq!(
            make("a\nb\nc\n", "a\nx\ny\nc\n"),
            [
                Row::context(0, 0),
                Row {
                    left: Some(1),
                    right: Some(1),
                    kind: RowKind::Modified
                },
                added(2),
                Row::context(2, 3),
            ]
        );
    }

    #[test]
    fn context_outside_hunks_is_kept() {
        let old = "0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let rows = make(old, &old.replace("5", "changed"));
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], Row::context(0, 0));
        assert_eq!(rows[9], Row::context(9, 9));
    }

    #[test]
    fn a_new_file_has_no_left_lines() {
        assert_eq!(make("", "a\nb"), [added(0), added(1)]);
    }

    #[test]
    fn a_deleted_file_has_no_right_lines() {
        assert_eq!(make("a\nb\n", ""), [removed(0), removed(1)]);
    }

    #[test]
    fn unified_orders_removed_before_added() {
        assert_eq!(
            unified(&make("a\nb\nc", "x\ny\nc")),
            [
                removed(0),
                removed(1),
                added(0),
                added(1),
                Row::context(2, 2),
            ]
        );
    }

    #[test]
    fn the_mode_toggle_keeps_the_top_line() {
        let split = make("a\nb\nc", "x\ny\nz\nc");
        let combined = unified(&split);
        assert_eq!(anchor(&split, &combined, 1), 1);
        assert_eq!(anchor(&split, &combined, 2), 4);
        assert_eq!(anchor(&combined, &split, 4), 2);
        assert_eq!(anchor(&combined, &split, 5), 3);
    }

    #[test]
    fn change_starts_name_each_block_once() {
        let split = make("a\nb\nc\nd\ne", "x\ny\nc\nz\ne");
        assert_eq!(change_starts(&split), [0, 3]);
        assert_eq!(change_starts(&unified(&split)), [0, 5]);
    }

    #[test]
    fn fifty_thousand_lines_with_a_thousand_hunks_build_one_row_per_line() {
        let old: String = (0..50_000).map(|line| format!("old {line}\n")).collect();
        let new: String = old
            .split_inclusive('\n')
            .enumerate()
            .map(|(i, line)| {
                if i % 50 == 25 {
                    format!("new {i}\n")
                } else {
                    line.to_owned()
                }
            })
            .collect();
        let hunks = tempest_diff::diff_lines(old.as_bytes(), new.as_bytes());
        assert_eq!(hunks.len(), 1000);
        let split = side_by_side(50_000, 50_000, &hunks);
        assert_eq!(split.len(), 50_000);
        assert_eq!(change_starts(&split).len(), 1000);
        assert_eq!(unified(&split).len(), 51_000);
    }

    #[test]
    fn hunk_rows_keep_the_index_of_each_hunk_line() {
        let hunks = tempest_diff::diff_lines(b"a\nb\nc\n", b"a\nx\nc\n");
        let rows = from_hunks(&hunks);
        assert_eq!(
            rows[0]
                .iter()
                .map(|row| (row.hunk_line, row.row, row.text.as_slice()))
                .collect::<Vec<_>>(),
            [
                (0, Row::context(0, 0), &b"a\n"[..]),
                (1, removed(1), &b"b\n"[..]),
                (2, added(1), &b"x\n"[..]),
                (3, Row::context(2, 2), &b"c\n"[..]),
            ]
        );
    }
}
