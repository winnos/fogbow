//! Git History paging and path presentation.

use std::path::{Path, PathBuf};

use tempest_git::{CommitSummary, PathChange, PathHistoryEntry, RangeHistoryEntry};

use super::menu::relative_path;

pub const PATH_PAGE: usize = 200;
pub const RANGE_PAGE: usize = 100;
pub const PREFETCH: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    File(PathBuf),
    Folder(PathBuf),
    Lines { path: PathBuf, start: u32, end: u32 },
}

impl Scope {
    pub fn path(&self) -> &Path {
        match self {
            Self::File(path) | Self::Folder(path) | Self::Lines { path, .. } => path,
        }
    }
}

pub struct Row {
    pub commit: CommitSummary,
    pub path: PathBuf,
    pub previous_path: Option<PathBuf>,
    pub change: Option<PathChange>,
}

impl From<PathHistoryEntry> for Row {
    fn from(entry: PathHistoryEntry) -> Self {
        Self {
            commit: entry.commit,
            path: entry.path,
            previous_path: entry.previous_path,
            change: Some(entry.change),
        }
    }
}

impl From<RangeHistoryEntry> for Row {
    fn from(entry: RangeHistoryEntry) -> Self {
        Self {
            commit: entry.commit,
            path: entry.path,
            previous_path: entry.previous_path,
            change: None,
        }
    }
}

pub struct HistoryModel {
    pub scope: Scope,
    pub title: String,
    pub rows: Vec<Row>,
    pub uncommitted: bool,
    pub exhausted: bool,
    pub loading: bool,
    pub fetched: usize,
    pub selected: Option<usize>,
    pub generation: u64,
    pub message: Option<&'static str>,
}

pub fn title(scope: &Scope, root: &Path, worktree: &Path) -> String {
    let path = scope.path();
    let relative = relative_path(root, path)
        .or_else(|| relative_path(worktree, path))
        .unwrap_or_else(|| path.to_owned());
    let path = if relative.as_os_str().is_empty() {
        Path::new(".")
    } else {
        &relative
    };
    let label = super::label::single_line(&path.to_string_lossy());
    match scope {
        Scope::Lines { start, end, .. } => format!("History: {label} (lines {start}–{end})"),
        _ => format!("History: {label}"),
    }
}

pub enum Entry<'a> {
    Uncommitted,
    Commit(&'a Row),
}

impl HistoryModel {
    pub fn new(scope: Scope, title: String, generation: u64) -> Self {
        Self {
            scope,
            title,
            rows: Vec::new(),
            uncommitted: false,
            exhausted: false,
            loading: false,
            fetched: 0,
            selected: None,
            generation,
            message: None,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len() + usize::from(self.uncommitted)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn entry(&self, index: usize) -> Option<Entry<'_>> {
        if self.uncommitted && index == 0 {
            return Some(Entry::Uncommitted);
        }
        self.rows
            .get(index - usize::from(self.uncommitted))
            .map(Entry::Commit)
    }

    pub fn needs_more(&self, visible_end: usize) -> bool {
        !self.loading && !self.exhausted && visible_end.saturating_add(PREFETCH) >= self.len()
    }

    pub fn adopt(&mut self, generation: u64, rows: Vec<Row>, fetched: usize, page: usize) -> bool {
        if self.generation != generation {
            return false;
        }
        self.loading = false;
        self.exhausted = fetched < page;
        self.fetched += fetched;
        self.rows.extend(rows);
        if self.rows.is_empty() && self.uncommitted {
            self.message = Some("The selected lines are not committed yet");
        }
        true
    }
}

/// A folder page may have several paths per commit. Git counts commit records for its skip.
pub fn commits_in_page(rows: &[Row]) -> usize {
    rows.chunk_by(|left, right| left.commit.oid == right.commit.oid)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> HistoryModel {
        HistoryModel::new(Scope::Folder("src".into()), "History: src".into(), 1)
    }

    fn row(oid: &str, path: &str) -> Row {
        Row {
            commit: CommitSummary {
                oid: oid.into(),
                parents: Vec::new(),
                author_name: String::new(),
                author_email: String::new(),
                author_time: 0,
                subject: String::new(),
                refs: Vec::new(),
            },
            path: path.into(),
            previous_path: None,
            change: None,
        }
    }

    #[test]
    fn the_title_is_project_relative_and_names_the_line_range() {
        let root = Path::new("/repo");
        let scope = Scope::Lines {
            path: root.join("src/cache.ts"),
            start: 2,
            end: 4,
        };
        assert_eq!(
            title(&scope, root, root),
            "History: src/cache.ts (lines 2–4)"
        );
    }

    #[test]
    fn a_short_page_marks_the_history_exhausted() {
        let mut model = model();
        assert!(!model.adopt(0, vec![row("old", "ignored.ts")], 1, PATH_PAGE));
        assert!(model.is_empty());
        assert!(model.adopt(1, vec![row("one", "src/one.ts")], 1, PATH_PAGE));
        assert!(model.exhausted);
        assert!(!model.needs_more(1));
    }

    #[test]
    fn the_next_page_is_requested_within_50_rows_of_the_end() {
        let mut model = model();
        model.adopt(
            1,
            (0..PATH_PAGE).map(|_| row("one", "src/file.ts")).collect(),
            PATH_PAGE,
            PATH_PAGE,
        );
        assert!(!model.needs_more(PATH_PAGE - 51));
        assert!(model.needs_more(PATH_PAGE - 50));
        model.loading = true;
        assert!(!model.needs_more(PATH_PAGE));
    }

    #[test]
    fn folder_paging_skips_by_commits_not_rows() {
        let mut model = model();
        let first = vec![row("two", "src/a.ts"), row("two", "src/b.ts")];
        let fetched = commits_in_page(&first);
        model.adopt(1, first, fetched, 1);
        assert_eq!(model.fetched, 1);
        assert!(!model.exhausted);
        let next = vec![row("one", "src/b.ts")];
        let fetched = commits_in_page(&next);
        model.adopt(1, next, fetched, 1);
        assert_eq!(model.fetched, 2);
        assert_eq!(model.rows.len(), 3);
    }

    #[test]
    fn the_uncommitted_row_is_first() {
        let mut model = model();
        model.uncommitted = true;
        model.adopt(1, vec![row("one", "src/one.ts")], 1, RANGE_PAGE);
        assert!(matches!(model.entry(0), Some(Entry::Uncommitted)));
        assert!(matches!(model.entry(1), Some(Entry::Commit(row)) if row.commit.oid == "one"));
        assert_eq!(model.message, None);
    }

    #[test]
    fn a_selection_with_no_committed_line_shows_its_message() {
        let mut model = model();
        model.uncommitted = true;
        model.adopt(1, Vec::new(), 0, RANGE_PAGE);
        assert_eq!(
            model.message,
            Some("The selected lines are not committed yet")
        );
        assert_eq!(model.len(), 1);
    }
}
