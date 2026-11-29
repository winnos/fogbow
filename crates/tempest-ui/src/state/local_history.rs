//! Model for a read-only Local History tab and its revision rows.
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    mem::MaybeUninit,
    ops::Range,
    path::{Path, PathBuf},
};

use tempest_diff::{Hunk, LineKind};
use tempest_history::{Event, EventKind, FileRevision, Revision};
use unicode_normalization::UnicodeNormalization;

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
    RecentGroup(u64),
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
    NoMatches,
    Failed(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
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
    Group {
        at_ms: u64,
        group: u64,
        kind: EventKind,
        label: Option<String>,
        files: Vec<FolderFile>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderFile {
    pub path: PathBuf,
    pub revision: Option<FileRevision>,
    pub deleted: bool,
    pub after: Option<FileRevision>,
}

impl Row {
    pub(crate) fn matching_content(
        &self,
        mut matches: impl FnMut(&FileRevision) -> bool,
    ) -> Option<Self> {
        match self {
            Self::Revision { revision } if matches(revision) => Some(self.clone()),
            Self::Group { files, .. }
                if files
                    .iter()
                    .filter_map(|file| file.revision.as_ref())
                    .any(&mut matches) =>
            {
                Some(self.clone())
            }
            Self::Saves { revisions, .. } => {
                let mut revisions: Vec<_> = revisions
                    .iter()
                    .filter(|revision| matches(revision))
                    .cloned()
                    .collect();
                match revisions.len() {
                    0 => None,
                    1 => revisions.pop().map(|revision| Self::Revision { revision }),
                    count => Some(Self::Saves { count, revisions }),
                }
            }
            _ => None,
        }
    }
}

pub(crate) fn fold_content(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).nfc().collect()
}

impl Row {
    pub fn kind_label(&self) -> &'static str {
        let kind = match self {
            Self::Revision { revision } => revision.kind,
            Self::Saves { .. } => return "Saves",
            Self::Label { .. } => return "Label",
            Self::Group { kind, .. } => Some(*kind),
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

    pub(crate) fn child_count(&self) -> usize {
        match self {
            Self::Saves { count, .. } => *count,
            Self::Group { files, .. } => files.len(),
            _ => 0,
        }
    }

    pub(crate) fn group_summary(&self) -> Option<String> {
        let Self::Group { label, files, .. } = self else {
            return None;
        };
        let count = files.len();
        let unit = if count == 1 { "file" } else { "files" };
        let title = label.as_deref().unwrap_or_else(|| self.kind_label());
        Some(format!("{title} · {count} {unit}"))
    }
}

pub(super) fn replaces_group_file(previous: &Event, event: &Event) -> bool {
    // Group comparisons for Tempest's own operations start from the before-image.
    if previous.object.is_some()
        && previous.kind == event.kind
        && matches!(
            event.kind,
            EventKind::Refactor | EventKind::Vcs | EventKind::Revert
        )
    {
        return false;
    }
    event.kind == EventKind::Delete || event.object.is_some() || previous.object.is_none()
}

pub fn folder_rows(events: &[Event], folder: &Path) -> Vec<Row> {
    let mut groups = BTreeMap::new();
    for event in events {
        let path = event.path.as_deref();
        if !path.map_or(folder.as_os_str().is_empty(), |path| {
            path.starts_with(folder)
        }) {
            continue;
        }
        let (representative, files) = groups
            .entry(event.group)
            .or_insert_with(|| (event, BTreeMap::new()));
        if let Some(path) = path {
            let file = files.entry(path).or_insert(event);
            if replaces_group_file(file, event) {
                *file = event;
            }
        }
        if (event.at_ms, event.kind != EventKind::Baseline)
            > (
                representative.at_ms,
                representative.kind != EventKind::Baseline,
            )
        {
            *representative = event;
        }
    }

    let mut rows: Vec<_> = groups
        .into_iter()
        .map(|(group, (event, files))| {
            let files = files
                .into_iter()
                .map(|(path, event)| FolderFile {
                    path: path.to_owned(),
                    revision: event_revision(event, path),
                    deleted: event.kind == EventKind::Delete,
                    after: None,
                })
                .collect();
            Row::Group {
                at_ms: event.at_ms,
                group,
                kind: event.kind,
                label: event.label.clone(),
                files,
            }
        })
        .collect();
    rows.sort_unstable_by_key(|row| match row {
        Row::Group { at_ms, group, .. } => Reverse((*at_ms, *group)),
        _ => unreachable!("only groups are collected"),
    });
    rows
}

fn unlabelled_save(revision: &FileRevision) -> bool {
    revision.kind == Some(EventKind::Save) && revision.label.is_none()
}

fn event_revision(event: &Event, path: &Path) -> Option<FileRevision> {
    Some(FileRevision {
        revision: Revision {
            id: event.id,
            saved_at_ms: event.at_ms,
            len: event.len,
        },
        object: event.object.clone()?,
        path: path.to_owned(),
        kind: Some(event.kind),
        label: None,
        group: Some(event.group),
    })
}

pub(crate) fn checkpoint_files(events: &[Event], checkpoint: u64) -> Vec<FolderFile> {
    let mut files: BTreeMap<PathBuf, &Event> = BTreeMap::new();
    for event in events
        .iter()
        .take_while(|event| event.group <= checkpoint)
        .filter(|event| event.group < checkpoint || event.kind == EventKind::Baseline)
    {
        let Some(path) = event.path.as_deref() else {
            continue;
        };
        if event.kind == EventKind::Delete {
            files.remove(path);
        } else if let Some(from) = &event.from {
            let moved: Vec<_> = files
                .range(from.clone()..)
                .take_while(|(path, _)| path.starts_with(from))
                .map(|(path, event)| (path.clone(), *event))
                .collect();
            for (old, event) in moved {
                files.remove(&old);
                let relative = old.strip_prefix(from).unwrap();
                let destination = if relative.as_os_str().is_empty() {
                    path.to_owned()
                } else {
                    path.join(relative)
                };
                files.insert(destination, event);
            }
        } else if event.object.is_some() && files.get(path).is_none_or(|prior| event.id >= prior.id)
        {
            files.insert(path.to_owned(), event);
        }
    }
    files
        .into_iter()
        .map(|(path, event)| FolderFile {
            revision: event_revision(event, &path),
            path,
            deleted: false,
            after: None,
        })
        .collect()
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
            Row::Saves { .. } | Row::Group { .. } => {
                unreachable!("only revisions and labels are collected")
            }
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

/// Map a zero-based, half-open range in the newer text into the older text.
pub fn track(mut range: Range<u32>, hunks: &[Hunk]) -> (bool, Range<u32>) {
    let mut touched = false;
    for hunk in hunks {
        let mut old = hunk.old_start - u32::from(hunk.old_lines != 0);
        let mut lines = hunk.lines.iter().peekable();
        while let Some(line) = lines.peek() {
            if line.kind == LineKind::Context {
                old += 1;
                lines.next();
                continue;
            }
            let start = old;
            let mut added = 0;
            while let Some(line) = lines.next_if(|line| line.kind != LineKind::Context) {
                old += u32::from(line.kind == LineKind::Removed);
                added += u32::from(line.kind == LineKind::Added);
            }
            // The range is already mapped past all preceding changes.
            let end = start + added;
            if range.is_empty()
                && start <= range.start
                && (range.start < end || range.start == start)
            {
                range = start..old;
                touched = true;
            } else if end <= range.start {
                range = (range.start - end + old)..(range.end - end + old);
            } else if start < range.end {
                range = range.start.min(start)..(old + range.end.saturating_sub(end));
                touched = true;
            }
        }
    }
    (touched, range)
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

    fn track_pair(old: &str, new: &str, range: Range<u32>) -> (bool, Range<u32>) {
        track(
            range,
            &tempest_diff::diff_lines(old.as_bytes(), new.as_bytes()),
        )
    }

    #[test]
    fn track_shifts_for_a_change_above_the_range() {
        assert_eq!(track_pair("a\nb\nc\n", "a\nx\nb\nc\n", 2..3), (false, 1..2));
    }

    #[test]
    fn track_ignores_a_change_below_the_range_even_with_shared_context() {
        assert_eq!(track_pair("a\nb\nc\n", "a\nb\nC\n", 0..1), (false, 0..1));
    }

    #[test]
    fn track_widens_a_selection_to_the_old_changed_block() {
        assert_eq!(
            track_pair("a\nb\nc\nz\n", "a\nB\nC\nD\nz\n", 2..3),
            (true, 1..3)
        );
    }

    #[test]
    fn track_touches_an_insertion_inside_the_range() {
        assert_eq!(track_pair("a\nb\nz\n", "a\nx\nb\nz\n", 0..3), (true, 0..2));
    }

    #[test]
    fn track_does_not_touch_an_insertion_just_above_the_range() {
        assert_eq!(track_pair("a\nb\n", "a\nx\nb\n", 2..3), (false, 1..2));
    }

    #[test]
    fn track_keeps_an_empty_anchor_when_the_selected_lines_disappear() {
        let (touched, anchor) = track_pair("a\nz\n", "a\nx\nz\n", 1..2);
        assert!(touched);
        assert_eq!(anchor, 1..1);
        assert_eq!(track_pair("a\ny\nz\n", "a\nz\n", anchor), (true, 1..2));
    }

    #[test]
    fn track_composes_runs_within_and_across_hunks() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nold\nz\n";
        let new = "x\na\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk\nnew\nz\n";
        assert_eq!(
            tempest_diff::diff_lines(old.as_bytes(), new.as_bytes()).len(),
            2
        );
        assert_eq!(track_pair(old, new, 3..13), (true, 2..12));
    }

    #[test]
    fn track_preserves_the_length_of_an_untouched_range() {
        assert_eq!(
            track_pair("x\na\nb\nc\nz\n", "a\nb\nc\nZ\n", 0..3),
            (false, 1..4)
        );
    }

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

    fn folder_event(group: u64, path: &str, kind: EventKind) -> Event {
        Event {
            id: group + 1,
            kind,
            label: None,
            path: Some(path.into()),
            object: Some(format!("object-{}", group + 1)),
            ..marker(group, 100, "")
        }
    }

    #[test]
    fn folder_groups_are_newest_first_even_at_the_same_time() {
        let a = folder_event(1, "src/a.ts", EventKind::Save);
        let b = folder_event(3, "src/b.ts", EventKind::External);
        let mut newer = folder_event(2, "src/c.ts", EventKind::Save);
        newer.at_ms += 1;
        let rows = folder_rows(&[a, b, newer], Path::new("src"));
        assert!(matches!(
            rows.as_slice(),
            [
                Row::Group { group: 2, .. },
                Row::Group { group: 3, .. },
                Row::Group { group: 1, .. },
            ]
        ));
    }

    #[test]
    fn folder_scope_filters_at_path_component_boundaries() {
        let inside = folder_event(1, "src/nested/a.ts", EventKind::Save);
        let outside = folder_event(1, "src-old/a.ts", EventKind::Save);
        let rows = folder_rows(&[inside, outside], Path::new("src"));
        let [Row::Group { files, .. }] = rows.as_slice() else {
            panic!("expected one group");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, Path::new("src/nested/a.ts"));
    }

    #[test]
    fn group_rows_show_the_label_or_kind_and_file_count() {
        let mut a = folder_event(1, "src/a.ts", EventKind::Refactor);
        a.label = Some("Rename symbol".into());
        let b = folder_event(1, "src/b.ts", EventKind::Refactor);
        let before = folder_event(4, "src/c.ts", EventKind::Baseline);
        let c = folder_event(4, "src/c.ts", EventKind::External);
        let rows = folder_rows(&[a, b, before, c], Path::new(""));
        assert_eq!(
            rows[0].group_summary().as_deref(),
            Some("External change · 1 file")
        );
        assert_eq!(
            rows[1].group_summary().as_deref(),
            Some("Rename symbol · 2 files")
        );
    }

    #[test]
    fn folder_groups_expose_one_child_per_changed_file() {
        let a = folder_event(1, "src/a.ts", EventKind::Save);
        let b = folder_event(1, "src/b.ts", EventKind::Save);
        let rows = folder_rows(&[a.clone(), b, a], Path::new("src"));
        assert_eq!(rows[0].child_count(), 2);
    }

    #[test]
    fn a_delete_event_marks_its_file_row_and_keeps_the_revision() {
        let event = folder_event(1, "a.ts", EventKind::Delete);
        let rows = folder_rows(std::slice::from_ref(&event), Path::new(""));
        let [Row::Group { files, .. }] = rows.as_slice() else {
            panic!("expected one group");
        };
        assert!(files[0].deleted);
        assert_eq!(files[0].revision.as_ref().unwrap().revision.id, event.id);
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
