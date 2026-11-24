use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{
    CommitSummary, GitError, Repository,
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

impl Repository {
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
        // Git only follows renames it emits. Walk the skipped commits too,
        // so later pages keep following the old name.
        let (git_skip, git_limit, parse_skip) = if follow {
            (0, limit.saturating_add(skip), skip)
        } else {
            (skip, limit, 0)
        };
        args.extend([
            "-M".into(),
            "--name-status".into(),
            "-z".into(),
            format!("--format={LOG_FORMAT}").into(),
            format!("--max-count={git_limit}").into(),
            format!("--skip={git_skip}").into(),
            "--".into(),
            self.pathspec(path),
        ]);
        let output = self.git.invoke(&args, &[], Mode::Read, None)?;
        parse_path_history(&output, parse_skip)
    }
}

fn parse_path_history(output: &[u8], skip: usize) -> Result<Vec<PathHistoryEntry>, GitError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let records = output
        .strip_suffix(b"\0")
        .ok_or_else(|| GitError::Parse("unterminated path history record".into()))?;
    let mut fields = records.split(|&byte| byte == 0).peekable();
    let mut entries = Vec::new();
    let mut remaining_skip = skip;
    while let Some(oid) = fields.next() {
        let emit = remaining_skip == 0;
        remaining_skip = remaining_skip.saturating_sub(1);
        let summary: Vec<_> = std::iter::once(oid)
            .chain(fields.by_ref().take(6))
            .collect();
        let commit = parse_summary(&summary)?;
        while let Some(status) = fields.next_if(|field| !is_oid(field)) {
            let status = status.strip_prefix(b"\n").unwrap_or(status);
            let change = match status.first() {
                Some(b'A') => PathChange::Added,
                Some(b'M' | b'T') => PathChange::Modified,
                Some(b'D') => PathChange::Deleted,
                Some(b'R') => PathChange::Renamed,
                Some(b'C') => PathChange::Copied,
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
            if emit {
                entries.push(PathHistoryEntry {
                    commit: commit.clone(),
                    path,
                    previous_path,
                    change,
                });
            }
        }
    }
    Ok(entries)
}

fn is_oid(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(valid_oid)
}
