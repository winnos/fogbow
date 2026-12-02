//! Git repository services for Tempest.

mod blame;
mod blob;
mod branch;
mod cherry_pick;
mod commit;
mod conflict;
mod diff;
mod discover;
mod graph;
mod history;
mod invoke;
mod log;
mod merge;
mod operation;
pub mod park;
mod progress;
mod rebase;
mod repo;
mod rollback;
mod sequence;
mod stage;
mod stash;
mod status;
mod sync;
mod watch;

mod clone;

#[doc(hidden)]
#[path = "../tests/support/ui_fixture.rs"]
pub mod fixture;

#[cfg(test)]
extern crate self as tempest_git;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
#[allow(dead_code, reason = "integration tests use additional fixture methods")]
mod test_support;

#[cfg(test)]
fn lock_hook_fixture() -> std::sync::MutexGuard<'static, ()> {
    // The stash fixtures can contend with the one-second commit hook deadline.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

use std::{fmt, path::PathBuf};

pub use blame::{Blame, BlameCommit, BlameLine, BlameMoves, BlameOptions};
pub use blob::Revision;
pub use branch::{Branch, DeleteOutcome, RemoteBranch};
pub use conflict::{ConflictSides, Region, ThreeWay, parse_conflict_markers};
pub use diff::DiffTarget;
pub use discover::{Discovered, discover};
pub use graph::{Edge, EdgeKind};
pub use history::RangeHistoryStart;
pub use history::{PathChange, PathHistoryEntry, RangeHistory, RangeHistoryEntry};
pub use log::{CommitSummary, GraphRow, LogCursor, LogPage, LogQuery, LogRefs};
pub use merge::MergeMode;
pub use operation::{
    Availability, OperationContext, OperationId, OperationInfo, OperationInput, OperationOutcome,
    OperationRequest, Selection, available, execute, operations,
};
pub use park::{ParkEntry, ParkFile, ParkFileStatus, ParkSelection, ParkStore, RestoreOutcome};
pub use progress::{Cancel, Progress};
pub use rebase::{PlanAction, PlanError, PlanStep, RebasePlan};
pub use repo::Repository;
pub use rollback::{RollbackAction, RollbackError, RollbackOptions, RolledBack};
pub use sequence::{Sequence, SequenceOutcome, StopReason, TodoLine};
pub use stash::{ApplyOutcome, PopOutcome, Stash, StashDropError};
pub use status::{Change, ConflictKind, Entry, Head, Status};
pub use sync::{
    BlockReason, Integrate, PushOptions, PushReport, PushedRef, RefStatus, Reject, RemoteFetch,
    SyncError, Tags, UpdateOutcome, Upstream,
};
use tempest_process::ProcessError;
pub use watch::{GitChange, GitWatcher};

pub use clone::{clone, clone_url_has_password};
pub use log::LogFilter;

#[derive(Debug)]
pub enum GitError {
    Untrusted,
    UntrustedWorktree(PathBuf),
    GitNotFound,
    UnsafeDirectory,
    OutsideProject,
    TimedOut,
    Dirty,
    IgnoredCheckout {
        path: PathBuf,
    },
    Park(String),
    NoSequence,
    Locked {
        path: PathBuf,
    },
    InvalidRebasePlan(Box<PlanError>),
    SequenceInProgress,
    UnresolvedConflicts {
        paths: Vec<PathBuf>,
    },
    Failed {
        code: Option<i32>,
        stderr: String,
    },
    StalePatch,
    ConflictHistory(tempest_history::HistoryError),
    ConflictNotSnapshotted,
    StaleStash {
        restored: bool,
        dropped: Option<String>,
    },
    HunkUnsupported(&'static str),
    Parse(String),
    Process(ProcessError),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("The project is not trusted"),
            Self::UntrustedWorktree(root) => {
                write!(f, "The worktree is not trusted: {}", root.display())
            }
            Self::GitNotFound => f.write_str("Git was not found on PATH"),
            Self::UnsafeDirectory => f.write_str("Git rejected the repository's ownership"),
            Self::OutsideProject => f.write_str("The repository does not contain the project"),
            Self::Locked { path } => write!(f, "Git operation is locked: {}", path.display()),
            Self::InvalidRebasePlan(error) => error.fmt(f),
            Self::NoSequence => f.write_str("No Git sequence supports this action"),
            Self::SequenceInProgress => f.write_str("A Git sequence is already in progress"),
            Self::UnresolvedConflicts { paths } => {
                write!(
                    f,
                    "Resolve the conflicts in {} path(s) before continuing",
                    paths.len()
                )
            }
            Self::Park(reason) => write!(f, "Parked changes: {reason}"),
            Self::Dirty => f.write_str("The index or worktree has changes"),
            Self::IgnoredCheckout { path } => {
                write!(
                    f,
                    "This operation would overwrite an ignored path: {}",
                    path.display()
                )
            }
            Self::TimedOut => f.write_str("Git timed out"),
            Self::Failed { code, stderr } => write!(f, "Git failed ({code:?}): {stderr}"),
            Self::StalePatch => f.write_str("The index changed since the patch was created"),
            Self::ConflictHistory(error) => write!(f, "Could not snapshot the conflict: {error}"),
            Self::ConflictNotSnapshotted => {
                f.write_str("Could not snapshot the conflict in Local History")
            }
            Self::StaleStash { restored, dropped } => {
                f.write_str("The stash stack changed before the entry could be dropped")?;
                if let Some(oid) = dropped {
                    if *restored {
                        write!(f, " (restored {oid})")?;
                    } else {
                        write!(f, " (could not restore {oid})")?;
                    }
                }
                Ok(())
            }
            Self::HunkUnsupported(reason) => write!(f, "Cannot stage this hunk: {reason}"),
            Self::Parse(reason) => write!(f, "Cannot parse Git output: {reason}"),
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for GitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Process(error) => Some(error),
            Self::ConflictHistory(error) => Some(error),
            Self::InvalidRebasePlan(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

fn path_from_bytes(bytes: Vec<u8>) -> Result<PathBuf, std::string::FromUtf8Error> {
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        Ok(OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).map(PathBuf::from)
    }
}

pub use commit::{ChangedFile, CommitDetails};
pub use stash::StashSaveOptions;
