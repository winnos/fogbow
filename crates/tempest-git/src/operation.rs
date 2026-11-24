use std::{path::Path, path::PathBuf};

use crate::{
    ApplyOutcome, Blame, BlameOptions, Branch, Change, Entry, GitError, LogPage, LogQuery,
    PathHistoryEntry, PopOutcome, RangeHistory, Repository, Stash, Status,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OperationId {
    Commit,
    SwitchBranch,
    Stage,
    Unstage,
    StashSave,
    StashApply,
    StashPop,
    StashDrop,
    Log,
    FileHistory,
    FolderHistory,
    RangeHistory,
    Blame,
}

impl OperationId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "git.commit",
            Self::SwitchBranch => "git.branch.switch",
            Self::Stage => "git.stage",
            Self::Unstage => "git.unstage",
            Self::StashSave => "git.stash.save",
            Self::StashApply => "git.stash.apply",
            Self::StashPop => "git.stash.pop",
            Self::StashDrop => "git.stash.drop",
            Self::Log => "git.log",
            Self::FileHistory => "git.history.file",
            Self::FolderHistory => "git.history.folder",
            Self::RangeHistory => "git.history.selection",
            Self::Blame => "git.blame",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        operations()
            .iter()
            .map(|info| info.id)
            .find(|kind| kind.as_str() == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationInput {
    None,
    Message,
    Branch,
    Stash,
    Paths,
    Path,
    LineRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationInfo {
    pub id: OperationId,
    pub label: &'static str,
    pub input: OperationInput,
}

pub fn operations() -> &'static [OperationInfo] {
    use OperationId as Id;
    use OperationInput as Input;
    const fn info(id: Id, label: &'static str, input: Input) -> OperationInfo {
        OperationInfo { id, label, input }
    }
    const OPERATIONS: &[OperationInfo] = &[
        info(Id::Commit, "Commit", Input::Message),
        info(Id::SwitchBranch, "Switch Branch", Input::Branch),
        info(Id::Stage, "Stage", Input::Paths),
        info(Id::Unstage, "Unstage", Input::Paths),
        info(Id::StashSave, "Stash Changes", Input::Message),
        info(Id::StashApply, "Apply Stash", Input::Stash),
        info(Id::StashPop, "Pop Stash", Input::Stash),
        info(Id::StashDrop, "Drop Stash", Input::Stash),
        info(Id::Log, "Show Log", Input::None),
        info(Id::FileHistory, "Show File History", Input::Path),
        info(Id::FolderHistory, "Show Folder History", Input::Path),
        info(
            Id::RangeHistory,
            "Show History for Selection",
            Input::LineRange,
        ),
        info(Id::Blame, "Annotate with Blame", Input::Path),
    ];
    OPERATIONS
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Worktree-relative path, as returned by status.
    pub path: PathBuf,
    pub is_dir: bool,
    pub lines: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationContext {
    pub status: Status,
    pub branches: Vec<Branch>,
    pub stashes: Vec<Stash>,
    pub merge_in_progress: bool,
    pub selection: Option<Selection>,
}

impl Repository {
    pub fn operation_context(
        &self,
        selection: Option<Selection>,
    ) -> Result<OperationContext, GitError> {
        Ok(OperationContext {
            status: self.status_for(None)?,
            branches: self.branches()?,
            stashes: self.stash_list()?,
            merge_in_progress: self.resolve_commit("MERGE_HEAD")?.is_some(),
            selection,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable(&'static str),
}

/// Determine availability from the supplied snapshot, without running Git.
pub fn available(id: OperationId, context: &OperationContext) -> Availability {
    let entries = &context.status.entries;
    let has_commit = context.status.head.oid.is_some();
    let index_changed = || {
        entries.iter().any(
            |entry| matches!(entry, Entry::Tracked { index, .. } if *index != Change::Unmodified),
        )
    };
    let worktree_changed = || {
        entries.iter().any(|entry| match entry {
            Entry::Tracked { worktree, .. } => *worktree != Change::Unmodified,
            Entry::Untracked { .. } | Entry::Conflicted { .. } => true,
        })
    };
    let selection = context.selection.as_ref();
    let selected_file = || {
        selection.filter(|selected| {
            !selected.is_dir
                && !entries.iter().any(
                    |entry| matches!(entry, Entry::Untracked { path } if *path == selected.path),
                )
        })
    };
    let check = |condition, message| {
        if condition {
            Availability::Available
        } else {
            Availability::Unavailable(message)
        }
    };
    match id {
        OperationId::Commit
            if entries
                .iter()
                .any(|entry| matches!(entry, Entry::Conflicted { .. })) =>
        {
            Availability::Unavailable("Resolve merge conflicts before committing")
        }
        OperationId::Commit => check(
            index_changed() || context.merge_in_progress,
            "No staged changes",
        ),
        OperationId::Unstage => check(index_changed(), "No staged changes"),
        OperationId::Stage => check(worktree_changed(), "No worktree changes"),
        OperationId::SwitchBranch => check(
            context.branches.iter().any(|branch| !branch.current),
            "No other local branch",
        ),
        OperationId::StashSave => check(
            has_commit && (index_changed() || worktree_changed()),
            "Stashing needs an existing commit and working or staged changes",
        ),
        OperationId::StashApply | OperationId::StashPop | OperationId::StashDrop => {
            check(!context.stashes.is_empty(), "No stashes")
        }
        OperationId::Log => check(has_commit, "No commit at HEAD"),
        OperationId::FileHistory | OperationId::Blame => {
            check(selected_file().is_some(), "Select a tracked file")
        }
        OperationId::FolderHistory => {
            check(selection.is_some_and(|item| item.is_dir), "Select a folder")
        }
        OperationId::RangeHistory => check(
            selected_file().is_some_and(|item| item.lines.is_some()),
            "Select lines in a tracked file",
        ),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationRequest<'a> {
    Commit {
        message: String,
    },
    SwitchBranch {
        name: String,
    },
    Stage {
        paths: Vec<PathBuf>,
    },
    Unstage {
        paths: Vec<PathBuf>,
    },
    StashSave {
        message: String,
        include_untracked: bool,
    },
    StashApply {
        oid: String,
    },
    StashPop {
        oid: String,
    },
    StashDrop {
        oid: String,
    },
    Log(LogQuery),
    FileHistory {
        path: PathBuf,
        skip: usize,
        limit: usize,
    },
    FolderHistory {
        path: PathBuf,
        skip: usize,
        limit: usize,
    },
    RangeHistory {
        path: PathBuf,
        start_line: u32,
        end_line: u32,
        skip: usize,
        limit: usize,
    },
    Blame {
        path: PathBuf,
        options: BlameOptions<'a>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationOutcome {
    Commit,
    SwitchBranch,
    Stage,
    Unstage,
    StashSave(Option<Stash>),
    StashApply(ApplyOutcome),
    StashPop(PopOutcome),
    StashDrop,
    Log(LogPage),
    FileHistory(Vec<PathHistoryEntry>),
    FolderHistory(Vec<PathHistoryEntry>),
    RangeHistory(RangeHistory),
    Blame(Blame),
}

pub fn execute(
    repository: &Repository,
    request: OperationRequest<'_>,
) -> Result<OperationOutcome, GitError> {
    use OperationOutcome as Done;
    use OperationRequest as Run;
    Ok(match request {
        Run::Commit { message } => {
            repository.commit(&message)?;
            Done::Commit
        }
        Run::SwitchBranch { name } => {
            repository.switch(&name)?;
            Done::SwitchBranch
        }
        Run::Stage { paths } => {
            repository.stage(&paths.iter().map(PathBuf::as_path).collect::<Vec<&Path>>())?;
            Done::Stage
        }
        Run::Unstage { paths } => {
            repository.unstage(&paths.iter().map(PathBuf::as_path).collect::<Vec<&Path>>())?;
            Done::Unstage
        }
        Run::StashSave {
            message,
            include_untracked,
        } => Done::StashSave(repository.stash_save(&message, include_untracked)?),
        Run::StashApply { oid } => Done::StashApply(repository.stash_apply(&oid)?),
        Run::StashPop { oid } => Done::StashPop(repository.stash_pop(&oid)?),
        Run::StashDrop { oid } => {
            repository.stash_drop(&oid)?;
            Done::StashDrop
        }
        Run::Log(query) => Done::Log(repository.log(&query)?),
        Run::FileHistory { path, skip, limit } => {
            Done::FileHistory(repository.file_history(&path, skip, limit)?)
        }
        Run::FolderHistory { path, skip, limit } => {
            Done::FolderHistory(repository.folder_history(&path, skip, limit)?)
        }
        Run::RangeHistory {
            path,
            start_line,
            end_line,
            skip,
            limit,
        } => {
            Done::RangeHistory(repository.range_history(&path, start_line, end_line, skip, limit)?)
        }
        Run::Blame { path, options } => Done::Blame(repository.blame(&path, &options)?),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn operation_catalog_contains_every_id_once_and_round_trips() {
        use OperationId::*;
        let expected = HashSet::from([
            Commit,
            SwitchBranch,
            Stage,
            Unstage,
            StashSave,
            StashApply,
            StashPop,
            StashDrop,
            Log,
            FileHistory,
            FolderHistory,
            RangeHistory,
            Blame,
        ]);
        assert_eq!(operations().len(), expected.len());
        assert_eq!(
            operations()
                .iter()
                .map(|entry| entry.id)
                .collect::<HashSet<_>>(),
            expected
        );
        let strings: HashSet<_> = operations().iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(strings.len(), operations().len());
        for entry in operations() {
            assert!(entry.id.as_str().starts_with("git."));
            assert_eq!(OperationId::from_id(entry.id.as_str()), Some(entry.id));
        }
        assert_eq!(OperationId::from_id("git.unknown"), None);
    }
}
