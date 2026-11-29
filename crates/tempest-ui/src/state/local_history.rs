//! Model for a read-only Local History tab and its file revision rows.
use std::{cmp::Reverse, mem::MaybeUninit, ops::Range, path::PathBuf};

use tempest_history::{Event, EventKind, FileRevision};

use super::git_view::{DiffBase, DiffTab, Rows};

/// All scope paths are project-relative.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Scope {
    File(PathBuf),
    Folder(PathBuf),
    Selection { path: PathBuf, lines: Range<u32> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Select {
    Revision(u64),
    Group(u64),
}

pub struct HistoryTab {
    pub scope: Scope,
    pub diff: DiffTab,
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
    pub filter: String,
    pub status: Status,
}

impl HistoryTab {
    /// The diff path is the absolute target path when this tab belongs to a file.
    pub fn new(scope: Scope, path: PathBuf) -> Self {
        Self {
            scope,
            diff: DiffTab::new(path, DiffBase::LocalHistory),
            rows: Vec::new(),
            selected: None,
            filter: String::new(),
            status: Status::Loading,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    Empty,
    Failed(String),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Row {
    Revision {
        revision: FileRevision,
    },
    Saves {
        count: usize,
        revisions: Vec<FileRevision>,
    },
    Label {
        at_ms: u64,
        group: u64,
        text: String,
    },
}

impl Row {
    pub fn kind_label(&self) -> &'static str {
        let kind = match self {
            Self::Revision { revision } => revision.kind,
            Self::Saves { .. } => return "Saves",
            Self::Label { .. } => return "Label",
        };
        match kind {
            Some(EventKind::Save) => "Save",
            Some(EventKind::Baseline) => "Baseline",
            Some(EventKind::External) => "External change",
            Some(EventKind::Refactor) => "Refactoring",
            Some(EventKind::Vcs) => "Version control",
            Some(EventKind::Revert) => "Revert",
            Some(EventKind::Label) => "Label",
            Some(EventKind::Delete) => "Delete",
            Some(EventKind::Rename) => "Rename",
            None => "Stored",
        }
    }
}

fn unlabelled_save(revision: &FileRevision) -> bool {
    revision.kind == Some(EventKind::Save) && revision.label.is_none()
}

pub fn file_rows(revisions: &[FileRevision], labels: &[Event]) -> Vec<Row> {
    let mut rows: Vec<_> = revisions
        .iter()
        .cloned()
        .map(|revision| Row::Revision { revision })
        .collect();
    rows.extend(labels.iter().filter_map(|event| {
        if event.kind != EventKind::Label {
            return None;
        }
        Some(Row::Label {
            at_ms: event.at_ms,
            group: event.group,
            text: event.label.clone()?,
        })
    }));
    // Revision and label group IDs share the store counter, including within one millisecond.
    rows.sort_unstable_by_key(|row| {
        Reverse(match row {
            Row::Revision { revision } => (revision.revision.saved_at_ms, revision.revision.id),
            Row::Label { at_ms, group, .. } => (*at_ms, *group),
            Row::Saves { .. } => unreachable!("save rows are grouped after sorting"),
        })
    });

    let mut grouped = Vec::with_capacity(rows.len());
    let mut rows = rows.into_iter().peekable();
    while let Some(row) = rows.next() {
        let revision = match row {
            Row::Revision { revision } if unlabelled_save(&revision) => revision,
            row => {
                grouped.push(row);
                continue;
            }
        };
        let at_ms = revision.revision.saved_at_ms;
        let within_minute = |candidate: &Row| {
            matches!(candidate, Row::Revision { revision: save }
                if unlabelled_save(save) && at_ms - save.revision.saved_at_ms <= 60_000)
        };
        let Some(Row::Revision { revision: older }) = rows.next_if(within_minute) else {
            grouped.push(Row::Revision { revision });
            continue;
        };
        let mut revisions = vec![revision, older];
        while let Some(Row::Revision { revision }) = rows.next_if(within_minute) {
            revisions.push(revision);
        }
        grouped.push(Row::Saves {
            count: revisions.len(),
            revisions,
        });
    }
    grouped
}

pub(crate) struct Block {
    pub left: Range<u32>,
    pub right: Range<u32>,
}

pub(crate) fn change_block(rows: &Rows, change: usize) -> Block {
    let start = rows.changes[change];
    let end = rows
        .changes
        .get(change + 1)
        .copied()
        .unwrap_or(rows.rows.len());
    let previous = start.checked_sub(1).map(|index| rows.rows[index]);
    let left = previous.and_then(|row| row.left).map_or(0, |line| line + 1);
    let right = previous
        .and_then(|row| row.right)
        .map_or(0, |line| line + 1);
    let (removed, added) = rows.rows[start..end]
        .iter()
        .take_while(|row| row.kind != super::diff_view::RowKind::Context)
        .fold((0, 0), |(left, right), row| {
            (
                left + u32::from(row.left.is_some()),
                right + u32::from(row.right.is_some()),
            )
        });
    Block {
        left: left..left + removed,
        right: right..right + added,
    }
}

pub fn time_label(at_ms: u64, now_ms: u64) -> String {
    let Some(at) = local_time(at_ms) else {
        return "Unknown time".into();
    };
    if local_time(now_ms).is_some_and(|now| (at.tm_year, at.tm_yday) == (now.tm_year, now.tm_yday))
    {
        format!("{:02}:{:02}", at.tm_hour, at.tm_min)
    } else {
        format!(
            "{:04}-{:02}-{:02}",
            i64::from(at.tm_year) + 1900,
            at.tm_mon + 1,
            at.tm_mday
        )
    }
}

fn local_time(at_ms: u64) -> Option<libc::tm> {
    let seconds = libc::time_t::try_from(at_ms / 1_000).ok()?;
    let mut time = MaybeUninit::uninit();
    // SAFETY: localtime_r reads seconds and initializes the caller's output on success.
    unsafe {
        (!libc::localtime_r(&seconds, time.as_mut_ptr()).is_null()).then(|| time.assume_init())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_history::Revision;

    fn revision(id: u64, at_ms: u64, kind: Option<EventKind>) -> FileRevision {
        FileRevision {
            revision: Revision {
                id,
                saved_at_ms: at_ms,
                len: 1,
            },
            object: format!("object-{id}"),
            path: "a.ts".into(),
            kind,
            label: None,
            group: kind.map(|_| id),
        }
    }

    fn marker(group: u64, at_ms: u64, text: &str) -> Event {
        Event {
            id: 0,
            at_ms,
            kind: EventKind::Label,
            group,
            label: Some(text.into()),
            path: None,
            from: None,
            index: None,
            object: None,
            len: 0,
        }
    }

    #[test]
    fn rows_are_newest_first() {
        let older = revision(1, 10, Some(EventKind::External));
        let newer = revision(3, 20, Some(EventKind::Refactor));
        assert_eq!(
            file_rows(&[older.clone(), newer.clone()], &[]),
            [
                Row::Revision { revision: newer },
                Row::Revision { revision: older },
            ],
        );
    }

    #[test]
    fn consecutive_saves_within_a_minute_share_one_row() {
        let newest = revision(3, 60_001, Some(EventKind::Save));
        let older = revision(2, 1, Some(EventKind::Save));
        let outside = revision(1, 0, Some(EventKind::Save));
        assert_eq!(
            file_rows(&[newest.clone(), older.clone(), outside.clone()], &[]),
            [
                Row::Saves {
                    count: 2,
                    revisions: vec![newest, older],
                },
                Row::Revision { revision: outside },
            ],
        );
    }

    #[test]
    fn a_label_between_saves_keeps_them_separate_even_in_the_same_millisecond() {
        let newest = revision(3, 1, Some(EventKind::Save));
        let older = revision(1, 1, Some(EventKind::Save));
        assert_eq!(
            file_rows(
                &[newest.clone(), older.clone()],
                &[marker(2, 1, "Milestone")]
            ),
            [
                Row::Revision { revision: newest },
                Row::Label {
                    at_ms: 1,
                    group: 2,
                    text: "Milestone".into()
                },
                Row::Revision { revision: older },
            ],
        );
    }

    #[test]
    fn a_label_line_appears_at_its_own_time() {
        let newest = revision(4, 30, None);
        let older = revision(1, 10, None);
        let mut unrelated = marker(3, 25, "Refactor");
        unrelated.kind = EventKind::Refactor;
        assert_eq!(
            file_rows(
                &[newest.clone(), older.clone()],
                &[marker(2, 20, "Milestone"), unrelated]
            ),
            [
                Row::Revision { revision: newest },
                Row::Label {
                    at_ms: 20,
                    group: 2,
                    text: "Milestone".into()
                },
                Row::Revision { revision: older },
            ],
        );
    }

    #[test]
    fn a_revision_without_an_event_is_stored() {
        let rows = file_rows(&[revision(1, 10, None)], &[]);
        assert_eq!(rows[0].kind_label(), "Stored");
    }

    #[test]
    fn a_timestamp_today_shows_a_clock_time() {
        let stamp = 1_795_000_000_000;
        let label = time_label(stamp, stamp);
        let (hour, minute) = label.split_once(':').unwrap();
        assert_eq!((hour.len(), minute.len()), (2, 2));
        assert!(hour.parse::<u32>().unwrap() < 24);
        assert!(minute.parse::<u32>().unwrap() < 60);
    }

    #[test]
    fn a_timestamp_on_another_day_shows_a_date() {
        let stamp = 1_795_000_000_000;
        let label = time_label(stamp, stamp + 3 * 86_400_000);
        let parts = label.split('-').collect::<Vec<_>>();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "2026");
        assert_eq!(parts[1], "11");
        assert!((1..=30).contains(&parts[2].parse::<u32>().unwrap()));
    }

    #[test]
    fn empty_history_has_no_rows() {
        assert!(file_rows(&[], &[]).is_empty());
    }

    fn assert_blocks(left: &[u8], right: &[u8], expected: &[(Range<u32>, Range<u32>)]) {
        use crate::state::git_view::{DiffMode, DiffRows};

        let diff = DiffRows::build(left, right).unwrap();
        for mode in [DiffMode::SideBySide, DiffMode::Unified] {
            let rows = diff.layout(mode);
            let blocks: Vec<_> = (0..rows.changes.len())
                .map(|change| {
                    let block = change_block(rows, change);
                    (block.left, block.right)
                })
                .collect();
            assert_eq!(blocks, expected, "{mode:?}");
        }
    }

    #[test]
    fn a_modified_run_includes_all_changed_lines_on_each_side() {
        assert_blocks(b"a\nb\nc\nz\n", b"a\nnew\nz\n", &[(1..3, 1..2)]);
    }

    #[test]
    fn an_insertion_anchors_the_empty_left_range() {
        assert_blocks(b"a\nz\n", b"a\nb\nc\nz\n", &[(1..1, 1..3)]);
    }

    #[test]
    fn a_deletion_anchors_the_empty_right_range() {
        assert_blocks(b"a\nb\nc\nz\n", b"a\nz\n", &[(1..3, 1..1)]);
    }

    #[test]
    fn the_first_line_and_an_empty_file_anchor_at_zero() {
        assert_blocks(b"old\nz\n", b"new\nz\n", &[(0..1, 0..1)]);
        assert_blocks(b"", b"new", &[(0..0, 0..1)]);
    }

    #[test]
    fn the_last_line_is_included_with_or_without_a_terminator() {
        assert_blocks(b"a\nold", b"a\nnew\n", &[(1..2, 1..2)]);
        assert_blocks(b"a\n", b"a\nlast", &[(1..1, 1..2)]);
        assert_blocks(b"a\nlast", b"a\n", &[(1..2, 1..1)]);
    }

    #[test]
    fn two_runs_in_one_hunk_are_two_change_blocks() {
        let left = b"one\nmiddle\nthree\n";
        let right = b"first\nmiddle\nthird\n";
        assert_eq!(tempest_diff::diff_lines(left, right).len(), 1);
        assert_blocks(left, right, &[(0..1, 0..1), (2..3, 2..3)]);
    }
}
