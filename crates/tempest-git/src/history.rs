use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use tempest_diff::{Hunk, LineKind, parse_unified};

use crate::{
    CommitSummary, DiffTarget, GitError, Repository,
    invoke::Mode,
    log::{LOG_FLAGS, LOG_FORMAT, parse_summary, valid_oid},
    path_from_bytes,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHistoryEntry {
    pub commit: CommitSummary,
    pub path: PathBuf,
    pub previous_path: Option<PathBuf>,
    pub change: PathChange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeHistoryEntry {
    pub commit: CommitSummary,
    pub path: PathBuf,
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeHistory {
    pub entries: Vec<RangeHistoryEntry>,
    pub uncommitted: bool,
}

impl Repository {
    /// List history for a one-based, inclusive range in the working file.
    pub fn range_history(
        &self,
        path: &Path,
        start_line: u32,
        end_line: u32,
        skip: usize,
        limit: usize,
    ) -> Result<RangeHistory, GitError> {
        if start_line == 0 || start_line > end_line {
            return Err(GitError::Failed {
                code: None,
                stderr: "Invalid working-file line range".into(),
            });
        }
        let patches = self.diff(DiffTarget::WorktreeVsHead, Some(path))?;
        let pathspec = self.pathspec(path);
        let mut mapping = RangeMapping {
            start: i64::from(start_line),
            end: i64::from(end_line) + 1,
            committed: Vec::new(),
            uncommitted: false,
        };
        if let Some(patch) = patches.first() {
            if patch.binary {
                return Err(GitError::Failed {
                    code: None,
                    stderr: "Line history requires a text file".into(),
                });
            }
            mapping.map(&patch.hunks);
        } else {
            let mut args = ["ls-files", "-z", "--"].map(OsString::from).to_vec();
            args.push(pathspec.clone());
            if self.git.invoke(&args, &[], Mode::Read, None)?.is_empty() {
                mapping.uncommitted = true;
            } else {
                mapping.unchanged(1, 1, mapping.end);
            }
        }
        let mut history = RangeHistory {
            entries: Vec::new(),
            uncommitted: mapping.uncommitted,
        };
        if limit > 0 && !mapping.committed.is_empty() {
            let mut args = ["-c", "log.follow=false", "log"]
                .map(OsString::from)
                .to_vec();
            args.extend(LOG_FLAGS.iter().map(OsString::from));
            args.extend([
                "--src-prefix=a/".into(),
                "--dst-prefix=b/".into(),
                format!("--format=%x00{LOG_FORMAT}%x00").into(),
                format!("--max-count={limit}").into(),
                format!("--skip={skip}").into(),
            ]);
            for (start, end) in mapping.committed {
                let mut range = OsString::from(format!("{start},{end}:"));
                range.push(&pathspec);
                args.extend(["-L".into(), range]);
            }
            let result = self.git.invoke(&args, &[], Mode::Read, None)?;
            let path = path.strip_prefix(&self.worktree).unwrap_or(path);
            history.entries = parse_range_history(&result, path)?;
        }
        Ok(history)
    }

    /// List commits and paths for a file, following detected renames.
    pub fn file_history(
        &self,
        path: &Path,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<PathHistoryEntry>, GitError> {
        self.path_history(path, skip, limit, true)
    }

    /// List commits touching this folder. The limit counts commits, not entries.
    pub fn folder_history(
        &self,
        path: &Path,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<PathHistoryEntry>, GitError> {
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        self.path_history(path, skip, limit, false)
    }

    fn path_history(
        &self,
        path: &Path,
        skip: usize,
        limit: usize,
        follow: bool,
    ) -> Result<Vec<PathHistoryEntry>, GitError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut args = if follow {
            ["log", "--follow"].map(OsString::from).to_vec()
        } else {
            ["-c", "log.follow=false", "log"]
                .map(OsString::from)
                .to_vec()
        };
        args.extend(LOG_FLAGS.iter().map(OsString::from));
        args.extend([
            if follow {
                "--cc"
            } else {
                "--diff-merges=first-parent"
            }
            .into(),
            "-M".into(),
            "--name-status".into(),
            "-z".into(),
            format!("--format={LOG_FORMAT}").into(),
            format!("--skip={}", if follow { 0 } else { skip }).into(),
        ]);
        let limit_arg = args.len();
        let wanted = if follow {
            skip.saturating_add(limit)
        } else {
            limit
        };
        let mut git_limit = wanted;
        args.extend([
            format!("--max-count={git_limit}").into(),
            "--".into(),
            self.pathspec(path),
        ]);
        loop {
            let output = self.git.invoke(&args, &[], Mode::Read, None)?;
            let mut commits = parse_path_history(&output)?;
            let consumed = commits.len();
            commits.retain(|paths| !paths.is_empty());
            if !follow || commits.len() >= wanted || consumed < git_limit || git_limit == usize::MAX
            {
                return Ok(commits
                    .into_iter()
                    .skip(if follow { skip } else { 0 })
                    .take(limit)
                    .flatten()
                    .collect());
            }
            // Keep walking from HEAD for rename detection. Combined diffs
            // can count merges without printing any changed paths for them.
            git_limit = git_limit.saturating_mul(2);
            args[limit_arg] = format!("--max-count={git_limit}").into();
        }
    }
}

fn parse_path_history(output: &[u8]) -> Result<Vec<Vec<PathHistoryEntry>>, GitError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let records = output
        .strip_suffix(b"\0")
        .ok_or_else(|| GitError::Parse("unterminated path history record".into()))?;
    let mut fields = records.split(|&byte| byte == 0).peekable();
    let mut commits = Vec::new();
    while let Some(oid) = fields.next() {
        let summary: Vec<_> = std::iter::once(oid)
            .chain(fields.by_ref().take(6))
            .collect();
        let commit = parse_summary(&summary)?;
        let mut entries = Vec::new();
        while let Some(status) = fields.next_if(|field| !is_oid(field)) {
            let status = status.trim_ascii_start();
            if status.is_empty() {
                continue;
            }
            let change = match status {
                [b'A'] => PathChange::Added,
                [b'M' | b'T'] => PathChange::Modified,
                [b'D'] => PathChange::Deleted,
                [b'R', score @ ..] if score.iter().all(u8::is_ascii_digit) => PathChange::Renamed,
                [b'C', score @ ..] if score.iter().all(u8::is_ascii_digit) => PathChange::Copied,
                combined
                    if combined
                        .iter()
                        .all(|byte| matches!(byte, b'A' | b'D' | b'M' | b'T' | b'R' | b'C')) =>
                {
                    if combined.iter().all(|&byte| byte == b'A') {
                        PathChange::Added
                    } else if combined.iter().all(|&byte| byte == b'D') {
                        PathChange::Deleted
                    } else {
                        PathChange::Modified
                    }
                }
                _ => return Err(GitError::Parse("invalid path history status".into())),
            };
            let mut read_path = || {
                let bytes = fields
                    .next()
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| GitError::Parse("missing path in history record".into()))?;
                path_from_bytes(bytes.to_vec()).map_err(|error| GitError::Parse(error.to_string()))
            };
            let first = read_path()?;
            let (path, previous_path) =
                if matches!(change, PathChange::Renamed | PathChange::Copied) {
                    (read_path()?, Some(first))
                } else {
                    (first, None)
                };
            entries.push(PathHistoryEntry {
                commit: commit.clone(),
                path,
                previous_path,
                change,
            });
        }
        commits.push(entries);
    }
    Ok(commits)
}

fn is_oid(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(valid_oid)
}

struct RangeMapping {
    start: i64,
    end: i64,
    committed: Vec<(i64, i64)>,
    uncommitted: bool,
}

impl RangeMapping {
    fn map(&mut self, hunks: &[Hunk]) {
        let (mut old, mut new) = (1, 1);
        for hunk in hunks {
            let old_start = i64::from(hunk.old_start) + i64::from(hunk.old_lines == 0);
            let new_start = i64::from(hunk.new_start) + i64::from(hunk.new_lines == 0);
            self.unchanged(old, new, new_start - new);
            (old, new) = (old_start, new_start);
            for line in &hunk.lines {
                match line.kind {
                    LineKind::Context => {
                        self.unchanged(old, new, 1);
                        old += 1;
                        new += 1;
                    }
                    LineKind::Added => {
                        self.uncommitted |= (self.start..self.end).contains(&new);
                        new += 1;
                    }
                    LineKind::Removed => old += 1,
                }
            }
        }
        self.unchanged(old, new, self.end - new);
    }

    fn unchanged(&mut self, old: i64, new: i64, len: i64) {
        let start = new.max(self.start);
        let end = (new + len).min(self.end);
        if start < end {
            let first = start + old - new;
            let last = end - 1 + old - new;
            if let Some((_, previous)) = self
                .committed
                .last_mut()
                .filter(|(_, previous)| *previous + 1 == first)
            {
                *previous = last;
            } else {
                self.committed.push((first, last));
            }
        }
    }
}

fn parse_range_history(
    output: &[u8],
    requested_path: &Path,
) -> Result<Vec<RangeHistoryEntry>, GitError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let records = output
        .strip_prefix(b"\0")
        .ok_or_else(|| GitError::Parse("missing range history record header".into()))?;
    let mut fields = records.split(|&byte| byte == 0).peekable();
    let mut entries = Vec::new();
    while fields.peek().is_some() {
        let summary: Vec<_> = fields.by_ref().take(7).collect();
        let commit = parse_summary(&summary)?;
        let patch = fields
            .next()
            .and_then(|patch| patch.strip_prefix(b"\n\n"))
            .ok_or_else(|| GitError::Parse("missing range history patch".into()))?;
        let files = parse_unified(patch).map_err(|error| GitError::Parse(error.to_string()))?;
        if files.is_empty() {
            entries.push(RangeHistoryEntry {
                commit,
                path: requested_path.to_owned(),
                hunks: Vec::new(),
            });
            continue;
        }
        for file in files {
            let path = file
                .new_path
                .ok_or_else(|| GitError::Parse("missing range history path".into()))?;
            entries.push(RangeHistoryEntry {
                commit: commit.clone(),
                path: path_from_bytes(path).map_err(|error| GitError::Parse(error.to_string()))?,
                hunks: file.hunks,
            });
        }
    }
    Ok(entries)
}
