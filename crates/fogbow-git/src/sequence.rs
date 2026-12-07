use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use fogbow_process::ProcessError;

use crate::{Cancel, Entry, GitError, Repository, Status, invoke::Mode, path_from_bytes};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sequence {
    None,
    /// A snapshot could not read the sequence files.
    Unreadable,
    Merge {
        head: String,
    },
    SquashMerge,
    CherryPick {
        head: Option<String>,
    },
    Revert {
        head: Option<String>,
    },
    Rebase {
        interactive: bool,
        head_name: Option<String>,
        onto: Option<String>,
        orig_head: Option<String>,
        done: Vec<TodoLine>,
        remaining: Vec<TodoLine>,
        stopped_at: Option<String>,
        reason: StopReason,
    },
    Am,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoLine {
    pub command: String,
    pub arguments: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    Conflict { paths: Vec<PathBuf> },
    ExecFailed { command: String },
    Other,
}

impl Repository {
    pub(crate) fn git_dir(&self) -> Result<PathBuf, GitError> {
        self.git_dir_cancellable(&Cancel::default())
    }

    fn git_dir_cancellable(&self, cancel: &Cancel) -> Result<PathBuf, GitError> {
        let output = self.git.invoke_read(
            &["rev-parse", "--absolute-git-dir"].map(OsString::from),
            &[],
            None,
            cancel,
        )?;
        path_from_bytes(output.strip_suffix(b"\n").unwrap_or(&output).to_vec())
            .map_err(|error| GitError::Parse(error.to_string()))
    }

    /// Read Git's per-worktree state fresh, including sessions started outside Fogbow.
    pub fn sequence(&self) -> Result<Sequence, GitError> {
        self.sequence_cancellable(&Cancel::default())
    }

    pub fn sequence_cancellable(&self, cancel: &Cancel) -> Result<Sequence, GitError> {
        let dir = self.git_dir_cancellable(cancel)?;
        let rebase_merge = dir.join("rebase-merge");
        let rebase_apply = dir.join("rebase-apply");
        if rebase_merge.is_dir() {
            return self.read_rebase(&dir, &rebase_merge, cancel);
        }
        if rebase_apply.is_dir() {
            if rebase_apply.join("applying").exists() {
                return Ok(Sequence::Am);
            }
            return self.read_rebase(&dir, &rebase_apply, cancel);
        }

        if let Some(head) = read_state(dir.join("MERGE_HEAD"))? {
            return Ok(Sequence::Merge { head });
        }
        if let Some(head) = read_state(dir.join("CHERRY_PICK_HEAD"))? {
            return Ok(Sequence::CherryPick { head: Some(head) });
        }
        if let Some(head) = read_state(dir.join("REVERT_HEAD"))? {
            return Ok(Sequence::Revert { head: Some(head) });
        }
        if let Some(todo) = read_state(dir.join("sequencer/todo"))? {
            // A missing opts file means Git used defaults. Surface read errors
            // for a present file that Git will need to continue the sequence.
            let _ = read_state(dir.join("sequencer/opts"))?;
            // The todo, rather than the options shared by both verbs, names the action.
            match todo_lines(Some(todo))
                .first()
                .map(|line| line.command.as_str())
            {
                Some("pick") => return Ok(Sequence::CherryPick { head: None }),
                Some("revert") => return Ok(Sequence::Revert { head: None }),
                _ => {}
            }
        }
        if read_state(dir.join("SQUASH_MSG"))?.is_some()
            && !conflict_paths(self.status_for_cancellable(None, cancel)?).is_empty()
        {
            return Ok(Sequence::SquashMerge);
        }
        Ok(Sequence::None)
    }

    fn read_rebase(
        &self,
        git_dir: &Path,
        dir: &Path,
        cancel: &Cancel,
    ) -> Result<Sequence, GitError> {
        let paths = conflict_paths(self.status_for_cancellable(None, cancel)?);
        let done = todo_lines(read_state(dir.join("done"))?);
        let remaining = todo_lines(read_state(dir.join("git-rebase-todo"))?);
        let failed_exec = done.last().filter(|last| {
            matches!(last.command.as_str(), "exec" | "x") && remaining.first() == Some(last)
        });
        let reason = if !paths.is_empty() {
            StopReason::Conflict { paths }
        } else if let Some(line) = failed_exec {
            StopReason::ExecFailed {
                command: line.arguments.clone(),
            }
        } else {
            StopReason::Other
        };
        Ok(Sequence::Rebase {
            interactive: dir.join("interactive").exists(),
            head_name: read_state(dir.join("head-name"))?,
            onto: read_state(dir.join("onto"))?,
            orig_head: read_state(dir.join("orig-head"))?,
            done,
            remaining,
            stopped_at: read_state(dir.join("stopped-sha"))?
                .or(read_state(git_dir.join("REBASE_HEAD"))?),
            reason,
        })
    }
}

pub(crate) fn conflict_paths(status: Status) -> Vec<PathBuf> {
    status
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Conflicted { path, .. } => Some(path),
            _ => None,
        })
        .collect()
}

fn read_state(path: PathBuf) -> Result<Option<String>, GitError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).trim_end().to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(GitError::Process(ProcessError::Io(error))),
    }
}

fn todo_lines(text: Option<String>) -> Vec<TodoLine> {
    text.as_deref()
        .unwrap_or_default()
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (command, arguments) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            TodoLine {
                command: command.to_owned(),
                arguments: arguments.trim_start().to_owned(),
            }
        })
        .collect()
}

#[derive(Debug)]
pub enum SequenceOutcome {
    Completed { head: String },
    Stopped(Sequence),
    Failed(GitError),
}

pub(crate) const SEQUENCE_CONFIG: &[&str] = &[
    "-c",
    "core.commentChar=#",
    "-c",
    "merge.autoStash=false",
    "-c",
    "rebase.autoSquash=false",
    "-c",
    "rebase.autoStash=false",
    "-c",
    "rebase.updateRefs=false",
    "-c",
    "rebase.missingCommitsCheck=error",
    "-c",
    "rebase.abbreviateCommands=false",
    "-c",
    "rebase.rescheduleFailedExec=true",
];

impl Repository {
    pub(crate) fn require_clean(&self, allow_untracked: bool) -> Result<(), GitError> {
        self.require_clean_cancellable(allow_untracked, &Cancel::default())
    }

    pub(crate) fn require_clean_cancellable(
        &self,
        allow_untracked: bool,
        cancel: &Cancel,
    ) -> Result<(), GitError> {
        let dirty = self
            .status_for_cancellable(None, cancel)?
            .entries
            .iter()
            .any(|entry| !allow_untracked || !matches!(entry, Entry::Untracked { .. }));
        if dirty {
            return Err(GitError::Dirty);
        }
        Ok(())
    }

    pub(crate) fn run_sequence(
        &self,
        args: &[&str],
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
    ) -> SequenceOutcome {
        self.run_sequence_cancellable(args, timeout, extra, &Cancel::default())
    }

    pub(crate) fn run_sequence_cancellable(
        &self,
        args: &[&str],
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
        cancel: &Cancel,
    ) -> SequenceOutcome {
        self.run_sequence_inner(args, timeout, extra, cancel)
            .unwrap_or_else(SequenceOutcome::Failed)
    }

    fn run_sequence_inner(
        &self,
        args: &[&str],
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
        cancel: &Cancel,
    ) -> Result<SequenceOutcome, GitError> {
        match self.invoke_sequence(args, timeout, extra, cancel) {
            Ok(_) => {
                let sequence = self.sequence_cancellable(cancel)?;
                if sequence != Sequence::None {
                    return Ok(SequenceOutcome::Stopped(sequence));
                }
                let head = self
                    .resolve_commit_cancellable("HEAD", cancel)?
                    .ok_or_else(|| GitError::Parse("missing HEAD after sequence command".into()))?;
                Ok(SequenceOutcome::Completed { head })
            }
            Err(error @ GitError::Failed { .. }) => match self.sequence_cancellable(cancel)? {
                Sequence::None => Err(error),
                sequence => Ok(SequenceOutcome::Stopped(sequence)),
            },
            Err(GitError::TimedOut) if args.first() == Some(&"rebase") => {
                match self.sequence_cancellable(cancel)? {
                    mut sequence @ Sequence::Rebase {
                        interactive: true, ..
                    } => {
                        if let Sequence::Rebase { reason, .. } = &mut sequence {
                            *reason = StopReason::Other;
                        }
                        Ok(SequenceOutcome::Stopped(sequence))
                    }
                    _ => Err(GitError::TimedOut),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn invoke_sequence(
        &self,
        args: &[&str],
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
        cancel: &Cancel,
    ) -> Result<Vec<u8>, GitError> {
        let args = SEQUENCE_CONFIG
            .iter()
            .chain(args)
            .map(OsString::from)
            .collect::<Vec<_>>();
        let env = [("GIT_EDITOR", OsStr::new("true"))]
            .into_iter()
            .chain(extra.iter().copied())
            .collect::<Vec<_>>();
        self.git
            .invoke_with_env_cancellable(&args, &[], Mode::Write, timeout, &env, Some(cancel))
    }

    pub(crate) fn require_no_sequence(&self) -> Result<(), GitError> {
        self.require_no_sequence_cancellable(&Cancel::default())
    }

    pub(crate) fn require_no_sequence_cancellable(&self, cancel: &Cancel) -> Result<(), GitError> {
        match self.sequence_cancellable(cancel)? {
            Sequence::None => Ok(()),
            _ => Err(GitError::SequenceInProgress),
        }
    }

    pub fn sequence_continue(&self, timeout: Option<Duration>) -> SequenceOutcome {
        let prepare = || {
            let sequence = self.sequence()?;
            let verb = sequence.verb()?;
            let paths = conflict_paths(self.status_for(None)?);
            if !paths.is_empty() {
                return Err(GitError::UnresolvedConflicts { paths });
            }
            Ok(match verb {
                "merge" => ["commit", "--no-edit"],
                _ => [verb, "--continue"],
            })
        };
        match prepare() {
            Ok(args) => self.finish_sequence_step(&args, timeout),
            Err(error) => SequenceOutcome::Failed(error),
        }
    }

    pub fn sequence_abort(&self) -> Result<(), GitError> {
        let sequence = self.sequence()?;
        let verb = sequence.verb()?;
        let dir = self.git_dir()?;
        let path = dir.join("index.lock");
        match fs::symlink_metadata(&path) {
            Ok(_) => return Err(GitError::Locked { path }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::Process(ProcessError::Io(error))),
        }
        let args = if sequence == Sequence::SquashMerge {
            ["reset", "--merge"]
        } else {
            [verb, "--abort"]
        };
        self.invoke_sequence(&args, None, &[], &Cancel::default())?;
        if verb == "rebase"
            && let Err(error) = crate::rebase::remove_rebase_scratch(&dir)
        {
            log_rebase_cleanup_error(&error);
        }
        Ok(())
    }

    pub fn sequence_skip(&self, timeout: Option<Duration>) -> SequenceOutcome {
        match self.sequence().and_then(|sequence| sequence.verb()) {
            Ok("merge") => SequenceOutcome::Failed(GitError::NoSequence),
            Ok(verb) => self.finish_sequence_step(&[verb, "--skip"], timeout),
            Err(error) => SequenceOutcome::Failed(error),
        }
    }
    fn finish_sequence_step(&self, args: &[&str], timeout: Option<Duration>) -> SequenceOutcome {
        let outcome = self.run_sequence(args, timeout, &[]);
        if args.first() == Some(&"rebase")
            && matches!(outcome, SequenceOutcome::Completed { .. })
            && let Err(error) = self
                .git_dir()
                .and_then(|dir| crate::rebase::remove_rebase_scratch(&dir))
        {
            log_rebase_cleanup_error(&error);
        }
        outcome
    }
}

fn log_rebase_cleanup_error(error: &GitError) {
    eprintln!("could not remove rebase scratch after Git completed: {error}");
}

impl Sequence {
    fn verb(&self) -> Result<&'static str, GitError> {
        match self {
            Self::Merge { .. } | Self::SquashMerge => Ok("merge"),
            Self::CherryPick { .. } => Ok("cherry-pick"),
            Self::Revert { .. } => Ok("revert"),
            Self::Rebase { .. } => Ok("rebase"),
            Self::None | Self::Unreadable | Self::Am => Err(GitError::NoSequence),
        }
    }
}
