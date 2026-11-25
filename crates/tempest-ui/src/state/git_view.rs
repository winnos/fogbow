//! Payloads for Git tabs in the document strip.
use std::path::PathBuf;

pub enum GitView {
    Diff(DiffTab),
}

impl GitView {
    pub(crate) fn same_key(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Diff(a), Self::Diff(b)) if a.base == b.base)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffBase {
    HeadVsWorktree,
    IndexVsHead,
    WorktreeVsIndex,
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
}

impl DiffTab {
    pub fn new(path: PathBuf, base: DiffBase) -> Self {
        Self {
            path,
            base,
            mode: DiffMode::SideBySide,
        }
    }
}
