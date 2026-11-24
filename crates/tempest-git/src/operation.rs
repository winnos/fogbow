use std::{path::Path, path::PathBuf};

use crate::{
    ApplyOutcome, Blame, BlameOptions, Branch, Change, Entry, GitError, LogPage, LogQuery,
    MergeMode, ParkEntry, ParkSelection, ParkStore, PathHistoryEntry, PopOutcome, RangeHistory,
    RebasePlan, Repository, RestoreOutcome, Sequence, SequenceOutcome, Stash, Status,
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
    Merge,
    Rebase,
    RebaseInteractive,
    CherryPick,
    SequenceContinue,
    SequenceAbort,
    SequenceSkip,
    ParkSave,
    ParkRestore,
    ParkDrop,
    ParkImport,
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
            Self::Merge => "git.merge",
            Self::Rebase => "git.rebase",
            Self::RebaseInteractive => "git.rebase.interactive",
            Self::CherryPick => "git.cherry-pick",
            Self::SequenceContinue => "git.sequence.continue",
            Self::SequenceAbort => "git.sequence.abort",
            Self::SequenceSkip => "git.sequence.skip",
            Self::ParkSave => "git.park.save",
            Self::ParkRestore => "git.park.restore",
            Self::ParkDrop => "git.park.drop",
            Self::ParkImport => "git.park.import",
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
    MergeOptions,
    RebaseOptions,
    RebasePlan,
    CherryPickOptions,
    ParkSelection,
    ParkEntry,
    Patch,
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
        info(Id::Merge, "Merge…", Input::MergeOptions),
        info(Id::Rebase, "Rebase…", Input::RebaseOptions),
        info(
            Id::RebaseInteractive,
            "Interactive Rebase…",
            Input::RebasePlan,
        ),
        info(Id::CherryPick, "Cherry-Pick…", Input::CherryPickOptions),
        info(Id::SequenceContinue, "Continue", Input::None),
        info(Id::SequenceAbort, "Abort", Input::None),
        info(Id::SequenceSkip, "Skip", Input::None),
        info(Id::ParkSave, "Park Changes…", Input::ParkSelection),
        info(Id::ParkRestore, "Unpark", Input::ParkEntry),
        info(Id::ParkDrop, "Drop Parked Changes", Input::ParkEntry),
        info(Id::ParkImport, "Import Patch…", Input::Patch),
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
    pub sequence: Sequence,
    pub selection: Option<Selection>,
}

impl Repository {
    pub fn operation_context(
        &self,
        selection: Option<Selection>,
    ) -> Result<OperationContext, GitError> {
        let status = self.status_for(None)?;
        let branches = self.branches()?;
        let stashes = self.stash_list()?;
        let sequence = match self.sequence() {
            Err(GitError::Process(tempest_process::ProcessError::Io(_))) => Sequence::Unreadable,
            result => result?,
        };
        Ok(OperationContext {
            status,
            branches,
            stashes,
            sequence,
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
    let no_sequence = context.sequence == Sequence::None;
    let supported_sequence = !matches!(
        context.sequence,
        Sequence::None | Sequence::Unreadable | Sequence::Am
    );
    let has_conflicts = || {
        entries
            .iter()
            .any(|entry| matches!(entry, Entry::Conflicted { .. }))
    };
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
        OperationId::Commit if has_conflicts() => {
            Availability::Unavailable("Resolve merge conflicts before committing")
        }
        OperationId::Commit => check(
            index_changed() || matches!(context.sequence, Sequence::Merge { .. }),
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
        OperationId::Merge
        | OperationId::Rebase
        | OperationId::RebaseInteractive
        | OperationId::CherryPick => {
            if !no_sequence {
                Availability::Unavailable("Finish the current Git operation first")
            } else {
                check(has_commit, "No commit at HEAD")
            }
        }
        OperationId::SequenceContinue if supported_sequence && has_conflicts() => {
            Availability::Unavailable("Resolve conflicts before continuing")
        }
        OperationId::SequenceContinue | OperationId::SequenceAbort => {
            check(supported_sequence, "No supported Git operation in progress")
        }
        OperationId::SequenceSkip => check(
            supported_sequence
                && !matches!(
                    context.sequence,
                    Sequence::Merge { .. } | Sequence::SquashMerge
                ),
            "No Git operation that supports skipping",
        ),
        OperationId::ParkSave => check(
            has_commit && (index_changed() || worktree_changed()),
            "Parking needs an existing commit and working or staged changes",
        ),
        OperationId::ParkRestore | OperationId::ParkDrop | OperationId::ParkImport => {
            Availability::Available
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
    Merge {
        revision: String,
        mode: MergeMode,
    },
    Rebase {
        upstream: String,
        onto: Option<String>,
    },
    RebaseInteractive(RebasePlan),
    CherryPick {
        oids: Vec<String>,
        record_origin: bool,
    },
    SequenceContinue,
    SequenceAbort,
    SequenceSkip,
    ParkSave {
        app_support: PathBuf,
        name: String,
        selection: ParkSelection,
    },
    ParkRestore {
        app_support: PathBuf,
        id: String,
        remove_when_clean: bool,
    },
    ParkDrop {
        app_support: PathBuf,
        id: String,
    },
    ParkImport {
        app_support: PathBuf,
        name: String,
        patch: Vec<u8>,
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
    SequenceCompleted { head: String },
    SequenceStopped(Sequence),
    SequenceAborted,
    ParkSaved(ParkEntry),
    ParkRestored,
    ParkRestoreConflicted { paths: Vec<PathBuf> },
    ParkDropped,
    ParkImported(ParkEntry),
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
        Run::Merge { revision, mode } => sequence_result(repository.merge(&revision, mode, None))?,
        Run::Rebase { upstream, onto } => {
            sequence_result(repository.rebase(&upstream, onto.as_deref(), None))?
        }
        Run::RebaseInteractive(plan) => {
            sequence_result(repository.rebase_interactive(&plan, None))?
        }
        Run::CherryPick {
            oids,
            record_origin,
        } => {
            let oids: Vec<_> = oids.iter().map(String::as_str).collect();
            sequence_result(repository.cherry_pick(&oids, record_origin, None))?
        }
        Run::SequenceContinue => sequence_result(repository.sequence_continue(None))?,
        Run::SequenceAbort => {
            repository.sequence_abort()?;
            Done::SequenceAborted
        }
        Run::SequenceSkip => sequence_result(repository.sequence_skip(None))?,
        Run::ParkSave {
            app_support,
            name,
            selection,
        } => Done::ParkSaved(ParkStore::open(&app_support, repository)?.save(&name, selection)?),
        Run::ParkRestore {
            app_support,
            id,
            remove_when_clean,
        } => match ParkStore::open(&app_support, repository)?.restore(&id, remove_when_clean) {
            RestoreOutcome::Clean => Done::ParkRestored,
            RestoreOutcome::Conflicted { paths } => Done::ParkRestoreConflicted { paths },
            RestoreOutcome::Failed(error) => return Err(error),
        },
        Run::ParkDrop { app_support, id } => {
            ParkStore::open(&app_support, repository)?.drop(&id)?;
            Done::ParkDropped
        }
        Run::ParkImport {
            app_support,
            name,
            patch,
        } => Done::ParkImported(ParkStore::open(&app_support, repository)?.import(&name, &patch)?),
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

fn sequence_result(outcome: SequenceOutcome) -> Result<OperationOutcome, GitError> {
    match outcome {
        SequenceOutcome::Completed { head } => Ok(OperationOutcome::SequenceCompleted { head }),
        SequenceOutcome::Stopped(sequence) => Ok(OperationOutcome::SequenceStopped(sequence)),
        SequenceOutcome::Failed(error) => Err(error),
    }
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
            Merge,
            Rebase,
            RebaseInteractive,
            CherryPick,
            SequenceContinue,
            SequenceAbort,
            SequenceSkip,
            ParkSave,
            ParkRestore,
            ParkDrop,
            ParkImport,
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
