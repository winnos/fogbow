//! Project event summaries and ordered filtering for Recent Changes.
use std::{collections::HashMap, path::Path};

use tempest_history::{Event, EventKind};
use unicode_normalization::UnicodeNormalization;

use super::local_history::{Scope, Select, replaces_group_file};

#[derive(Debug, Eq, PartialEq)]
pub struct Row {
    pub at_ms: u64,
    pub title: String,
    pub detail: Option<String>,
    pub target: (Scope, Select),
    search: Vec<String>,
}

struct Group<'a> {
    at_ms: u64,
    kind: EventKind,
    label: Option<&'a str>,
    files: HashMap<&'a Path, &'a Event>,
    external: bool,
}

pub fn rows(events: &[Event]) -> Vec<Row> {
    build(events, || {})
}

fn build(events: &[Event], mut compared: impl FnMut()) -> Vec<Row> {
    let mut groups = HashMap::new();
    for event in events {
        if matches!(event.kind, EventKind::Save | EventKind::Baseline) {
            continue;
        }
        let group = groups.entry(event.group).or_insert_with(|| Group {
            at_ms: event.at_ms,
            kind: event.kind,
            label: None,
            files: HashMap::new(),
            external: false,
        });
        group.external |= event.kind == EventKind::External;
        group.at_ms = group.at_ms.max(event.at_ms);
        group.label = group.label.or(event.label.as_deref());
        if let Some(path) = event.path.as_deref() {
            let previous = group.files.entry(path).or_insert(event);
            if replaces_group_file(previous, event) {
                *previous = event;
            }
        }
    }
    let mut ordered: Vec<_> = groups.into_iter().collect();
    ordered.sort_unstable_by(|(left_id, left), (right_id, right)| {
        compared();
        (right.at_ms, right_id).cmp(&(left.at_ms, left_id))
    });
    ordered
        .into_iter()
        .map(|(id, group)| group.row(id))
        .collect()
}

impl Group<'_> {
    fn row(self, id: u64) -> Row {
        let title = self
            .label
            .unwrap_or(match self.kind {
                EventKind::External | EventKind::Delete => "External change",
                EventKind::Refactor => "Refactoring",
                EventKind::Vcs => "Version control",
                EventKind::Revert => "Revert",
                EventKind::Label => "Label",
                EventKind::Rename => "Rename",
                EventKind::Save | EventKind::Baseline => unreachable!("filtered during grouping"),
            })
            .to_owned();
        // A watcher batch can start with a deletion and still hold external edits.
        let select = if self.external || self.kind == EventKind::Label {
            Select::RecentGroup(id)
        } else {
            Select::Group(id)
        };
        let target = (Scope::Folder(Default::default()), select);
        let (detail, target) = match self.files.len() {
            0 => (None, target),
            1 => {
                let (&path, &event) = self.files.iter().next().unwrap();
                let target = if event.id != 0
                    && !matches!(event.kind, EventKind::Delete | EventKind::External)
                {
                    (Scope::File(path.to_owned()), Select::Revision(event.id))
                } else {
                    target
                };
                (Some(path.to_string_lossy().into_owned()), target)
            }
            count => (Some(format!("{count} files")), target),
        };
        let search = std::iter::once(search_text(&title))
            .chain(self.files.values().flat_map(|event| {
                event
                    .path
                    .iter()
                    .chain(&event.from)
                    .map(|path| search_text(&path.to_string_lossy()))
            }))
            .collect();
        Row {
            at_ms: self.at_ms,
            title,
            detail,
            target,
            search,
        }
    }
}

pub fn matching<'a>(rows: &'a [Row], query: &str) -> impl Iterator<Item = usize> + 'a {
    let query = search_text(query.trim());
    rows.iter().enumerate().filter_map(move |(index, row)| {
        row.search
            .iter()
            .any(|text| text.contains(&query))
            .then_some(index)
    })
}

fn search_text(text: &str) -> String {
    text.nfc().flat_map(char::to_lowercase).collect()
}

pub(crate) fn relative_time(at_ms: u64, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "Just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..1_440 => format!("{} hr ago", minutes / 60),
        1_440..2_880 => "1 day ago".into(),
        _ => format!("{} days ago", minutes / 1_440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_history::EventKind::*;

    fn event(
        group: u64,
        at_ms: u64,
        kind: EventKind,
        path: Option<&str>,
        label: Option<&str>,
    ) -> Event {
        Event {
            id: if path.is_some() { group + 100 } else { 0 },
            at_ms,
            kind,
            group,
            path: path.map(Into::into),
            from: None,
            index: None,
            object: path.map(|_| "stored".into()),
            len: 4,
            label: label.map(Into::into),
        }
    }

    #[test]
    fn saves_and_baselines_do_not_qualify_even_when_labelled() {
        let events = [
            event(1, 1, Save, Some("save.ts"), Some("Save")),
            event(2, 2, Baseline, Some("baseline.ts"), Some("Baseline")),
            event(3, 3, External, Some("external.ts"), None),
        ];
        let rows = rows(&events);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "External change");
    }

    #[test]
    fn a_group_has_one_row_and_counts_each_path_once() {
        let events = [
            event(1, 1, Refactor, Some("a.ts"), Some("Rename")),
            event(1, 1, Refactor, Some("a.ts"), None),
            event(1, 1, Refactor, Some("b.ts"), None),
            event(1, 1, Baseline, Some("c.ts"), None),
        ];
        let rows = rows(&events);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].detail.as_deref(), Some("2 files"));
        assert_eq!(rows[0].target, (Scope::Folder("".into()), Select::Group(1)));
    }

    #[test]
    fn rows_show_a_label_or_kind_and_the_project_relative_path() {
        let events = [
            event(1, 1, External, Some("lib/a.ts"), None),
            event(2, 2, Vcs, Some("lib/b.ts"), Some("Before Checkout")),
        ];
        let rows = rows(&events);
        assert_eq!(rows[0].title, "Before Checkout");
        assert_eq!(rows[0].detail.as_deref(), Some("lib/b.ts"));
        assert_eq!(rows[1].title, "External change");
        assert_eq!(rows[1].detail.as_deref(), Some("lib/a.ts"));
    }

    #[test]
    fn rows_sort_by_time_then_group_newest_first() {
        let events = [
            event(1, 10, Label, None, Some("First")),
            event(2, 30, Revert, Some("a.ts"), None),
            event(3, 10, Label, None, Some("Second")),
        ];
        let rows = rows(&events);
        assert_eq!(
            rows.iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Revert", "Second", "First"]
        );
    }

    #[test]
    fn filter_matches_labels_and_every_path_without_changing_order() {
        let events = [
            event(1, 1, Label, None, Some("Tiếng Việt")),
            event(2, 2, Refactor, Some("src/foo.ts"), Some("Extract")),
            event(2, 2, Refactor, Some("src/TIẾNG.ts"), None),
            event(3, 3, External, Some("src/other.ts"), None),
        ];
        let rows = rows(&events);
        assert_eq!(matching(&rows, " TIẾNG ").collect::<Vec<_>>(), [1, 2]);
        assert_eq!(
            matching(&rows, "tie\u{302}\u{301}ng").collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(matching(&rows, "FOO.TS").collect::<Vec<_>>(), [1]);
        assert_eq!(matching(&rows, "").collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn an_unmatched_query_returns_no_rows() {
        let rows = rows(&[event(1, 1, Label, None, Some("Before cleanup"))]);
        assert_eq!(matching(&rows, "unrelated").next(), None);
    }

    #[test]
    fn timestamps_show_elapsed_time() {
        assert_eq!(relative_time(60_000, 59_999), "Just now");
        assert_eq!(relative_time(0, 8 * 60_000), "8 min ago");
        assert_eq!(relative_time(0, 2 * 3_600_000), "2 hr ago");
        assert_eq!(relative_time(0, 86_400_000), "1 day ago");
        assert_eq!(relative_time(0, 3 * 86_400_000), "3 days ago");
    }

    #[test]
    fn ten_thousand_groups_need_fewer_than_twenty_comparisons_per_event() {
        const N: u64 = 10_000;
        let events: Vec<_> = (0..N)
            .map(|i| event(i, (i * 7919) % N, Label, None, Some("Milestone")))
            .collect();
        let mut comparisons = 0;
        let rows = build(&events, || comparisons += 1);
        assert_eq!(rows.len(), N as usize);
        assert!(rows.windows(2).all(|pair| pair[0].at_ms > pair[1].at_ms));
        assert!(comparisons < (N as usize) * 20, "{comparisons} comparisons");
    }

    #[test]
    fn watcher_deletions_and_file_operations_are_visible() {
        let mut rename = event(1, 1, Rename, Some("src/new.ts"), None);
        rename.from = Some("src/old.ts".into());
        let events = [
            rename,
            event(2, 2, Delete, Some("src/deleted.ts"), None),
            event(3, 3, Delete, Some("src/trashed.ts"), Some("Move to Trash")),
        ];
        let rows = rows(&events);
        assert_eq!(
            rows.iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Move to Trash", "External change", "Rename"]
        );
        assert_eq!(matching(&rows, "old.ts").collect::<Vec<_>>(), [2]);
        assert_eq!(rows[1].target, (Scope::Folder("".into()), Select::Group(2)));
    }
}
