//! Payloads for Git tabs in the document strip.
use std::{ops::Range, path::PathBuf, sync::Arc};

use super::diff_view::{Row, change_starts, side_by_side, unified};
use super::git_markers::normalize_crlf;

pub enum GitView {
    Diff(DiffTab),
    Merge(super::merge::MergeTab),
    History(super::local_history::HistoryTab),
}

impl GitView {
    pub(crate) fn same_key(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Diff(a), Self::Diff(b)) => a.base == b.base,
            (Self::History(a), Self::History(b)) => a.scope == b.scope,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffBase {
    HeadVsWorktree,
    IndexVsHead,
    WorktreeVsIndex,
    LocalHistory,
    Revisions(RevisionKey),
    AgentProposal {
        session: u64,
        row: usize,
        edit_index: usize,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RevisionKey(pub(crate) usize);

#[derive(Debug, Eq, PartialEq)]
pub struct RevisionPair {
    pub left: Option<(String, PathBuf)>,
    pub right: (String, PathBuf),
}

impl RevisionPair {
    pub(crate) fn label(&self) -> String {
        let left = self
            .left
            .as_ref()
            .map_or("Empty", |(oid, _)| short_oid(oid));
        format!("{left} ↔ {}", short_oid(&self.right.0))
    }
}

pub(crate) fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DiffMode {
    #[default]
    SideBySide,
    Unified,
}

pub struct DiffTab {
    pub path: PathBuf,
    pub base: DiffBase,
    pub mode: DiffMode,
    pub(crate) content: Option<Result<Arc<DiffRows>, String>>,
    pub(crate) revision_label: Option<String>,
}

impl DiffTab {
    pub fn new(path: PathBuf, base: DiffBase) -> Self {
        Self {
            path,
            base,
            mode: DiffMode::SideBySide,
            content: None,
            revision_label: None,
        }
    }
}

impl DiffBase {
    pub fn label(self) -> &'static str {
        match self {
            Self::HeadVsWorktree => "HEAD ↔ Working Tree",
            Self::IndexVsHead => "HEAD ↔ Index",
            Self::WorktreeVsIndex => "Index ↔ Working Tree",
            Self::LocalHistory => "Revision ↔ Current",
            Self::Revisions(_) => "Revision ↔ Revision",
            Self::AgentProposal { .. } => "Agent edit",
        }
    }

    pub(crate) fn uses_worktree(self) -> bool {
        matches!(
            self,
            Self::HeadVsWorktree | Self::WorktreeVsIndex | Self::LocalHistory
        )
    }
}

impl DiffMode {
    pub(crate) fn other(self) -> Self {
        match self {
            Self::SideBySide => Self::Unified,
            Self::Unified => Self::SideBySide,
        }
    }
}

pub(crate) struct DiffText {
    text: String,
    lines: Vec<Range<usize>>,
    columns: usize,
}

impl DiffText {
    fn new(text: String) -> Self {
        let mut offset = 0;
        let mut columns = 0;
        let lines = text
            .split_inclusive('\n')
            .map(|line| {
                let content = line.strip_suffix('\n').unwrap_or(line);
                let start = offset;
                offset += line.len();
                columns = columns.max(
                    content
                        .chars()
                        .map(|ch| match ch {
                            '\t' => 4,
                            ch if ch.is_ascii() => 1,
                            _ => 2,
                        })
                        .sum(),
                );
                start..start + content.len()
            })
            .collect();
        Self {
            text,
            lines,
            columns,
        }
    }

    pub(crate) fn line(&self, index: u32) -> &str {
        &self.text[self.lines[index as usize].clone()]
    }
}

pub(crate) struct Rows {
    pub rows: Vec<Row>,
    pub changes: Vec<usize>,
}

impl Rows {
    fn new(rows: Vec<Row>) -> Self {
        let changes = change_starts(&rows);
        Self { rows, changes }
    }
}

pub(crate) struct DiffRows {
    pub left: DiffText,
    pub right: DiffText,
    pub columns: usize,
    pub hunks: usize,
    split: Rows,
    unified: Rows,
}

impl DiffRows {
    pub(crate) fn build(left: &[u8], right: &[u8]) -> Result<Arc<Self>, String> {
        let text = |bytes: &[u8]| {
            String::from_utf8(normalize_crlf(bytes).into_owned())
                .ok()
                .filter(|text| !text.contains('\0'))
                .ok_or_else(|| "Binary files cannot be displayed as text.".to_owned())
        };
        let left = DiffText::new(text(left)?);
        let right = DiffText::new(text(right)?);
        let hunks = tempest_diff::diff_lines(left.text.as_bytes(), right.text.as_bytes());
        let split = side_by_side(left.lines.len() as u32, right.lines.len() as u32, &hunks);
        let unified = Rows::new(unified(&split));
        Ok(Arc::new(Self {
            columns: left.columns.max(right.columns),
            left,
            right,
            hunks: hunks.len(),
            split: Rows::new(split),
            unified,
        }))
    }

    pub(crate) fn layout(&self, mode: DiffMode) -> &Rows {
        match mode {
            DiffMode::SideBySide => &self.split,
            DiffMode::Unified => &self.unified,
        }
    }

    pub(crate) fn line_count(&self) -> usize {
        self.left.lines.len().max(self.right.lines.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(left: &str, right: &str) -> RevisionPair {
        RevisionPair {
            left: Some((left.into(), "old.txt".into())),
            right: (right.into(), "new.txt".into()),
        }
    }

    #[test]
    fn revision_pairs_of_different_commits_are_different_tabs() {
        let tab = |key| GitView::Diff(DiffTab::new("file.txt".into(), DiffBase::Revisions(key)));
        assert!(tab(RevisionKey(0)).same_key(&tab(RevisionKey(0))));
        assert!(!tab(RevisionKey(0)).same_key(&tab(RevisionKey(1))));
    }

    #[test]
    fn a_revision_diff_does_not_use_the_worktree() {
        assert!(!DiffBase::Revisions(RevisionKey(0)).uses_worktree());
    }

    #[test]
    fn the_revision_label_shows_short_ids() {
        assert_eq!(
            pair("abcdef012345", "9876543210").label(),
            "abcdef0 ↔ 9876543"
        );
    }
}
