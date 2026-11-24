use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use tempest_process::ProcessError;

use crate::{Entry, GitError, Repository, Status, invoke::Mode, path_from_bytes};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sequence {
    None,
    Merge {
        head: String,
    },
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
        let output = self.git.invoke(
            &["rev-parse", "--absolute-git-dir"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        path_from_bytes(output.strip_suffix(b"\n").unwrap_or(&output).to_vec())
            .map_err(|error| GitError::Parse(error.to_string()))
    }

    /// Read Git's per-worktree state fresh, including sessions started outside Tempest.
    pub fn sequence(&self) -> Result<Sequence, GitError> {
        let dir = self.git_dir()?;
        let rebase_merge = dir.join("rebase-merge");
        let rebase_apply = dir.join("rebase-apply");
        if rebase_merge.is_dir() {
            return self.read_rebase(&dir, &rebase_merge);
        }
        if rebase_apply.is_dir() {
            if rebase_apply.join("applying").exists() {
                return Ok(Sequence::Am);
            }
            return self.read_rebase(&dir, &rebase_apply);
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
            // The todo records the verb even when no opts file was needed.
            // Options such as mainline and strategy are shared by both verbs.
            match todo_lines(Some(todo))
                .first()
                .map(|line| line.command.as_str())
            {
                Some("pick") => return Ok(Sequence::CherryPick { head: None }),
                Some("revert") => return Ok(Sequence::Revert { head: None }),
                _ => {}
            }
        }
        Ok(Sequence::None)
    }

    fn read_rebase(&self, git_dir: &Path, dir: &Path) -> Result<Sequence, GitError> {
        let paths = conflict_paths(self.status_for(None)?);
        let done = todo_lines(read_state(dir.join("done"))?);
        let remaining = todo_lines(read_state(dir.join("git-rebase-todo"))?);
        let reason = if paths.is_empty() {
            StopReason::Other
        } else {
            StopReason::Conflict { paths }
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
        let dirty = self
            .status_for(None)?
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
        timeout: Option<std::time::Duration>,
        extra: &[(&str, &std::ffi::OsStr)],
    ) -> SequenceOutcome {
        self.run_sequence_inner(args, timeout, extra)
            .unwrap_or_else(SequenceOutcome::Failed)
    }

    fn run_sequence_inner(
        &self,
        args: &[&str],
        timeout: Option<std::time::Duration>,
        extra: &[(&str, &std::ffi::OsStr)],
    ) -> Result<SequenceOutcome, GitError> {
        let args = SEQUENCE_CONFIG
            .iter()
            .chain(args)
            .map(OsString::from)
            .collect::<Vec<_>>();
        let env = [("GIT_EDITOR", std::ffi::OsStr::new("true"))]
            .into_iter()
            .chain(extra.iter().copied())
            .collect::<Vec<_>>();
        match self
            .git
            .invoke_with_env(&args, &[], Mode::Write, timeout, &env)
        {
            Ok(_) => {
                let head = self
                    .resolve_commit("HEAD")?
                    .ok_or_else(|| GitError::Parse("missing HEAD after sequence command".into()))?;
                Ok(SequenceOutcome::Completed { head })
            }
            Err(error @ GitError::Failed { .. }) => match self.sequence()? {
                Sequence::None => Err(error),
                sequence => Ok(SequenceOutcome::Stopped(sequence)),
            },
            Err(error) => Err(error),
        }
    }
}
