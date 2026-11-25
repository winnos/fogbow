use std::{
    collections::BTreeSet,
    ffi::OsString,
    fmt, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};
use tempest_diff::FileChange;
use tempest_history::{HistoryError, HistoryStore, Revision};

use crate::{Change, DiffTarget, Entry, GitError, Repository, invoke::Mode};

const HISTORY_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub struct RollbackOptions {
    pub delete_added: bool,
    pub delete_untracked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackAction {
    Restored,
    Recreated,
    Unstaged,
    Deleted,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolledBack {
    pub path: PathBuf,
    pub action: RollbackAction,
    /// The worktree revision, when rollback overwrites or removes working bytes.
    pub snapshot: Option<Revision>,
    /// The staged revision if rollback discards distinct staged bytes.
    pub index_snapshot: Option<Revision>,
}

#[derive(Debug)]
pub enum RollbackError {
    Git(GitError),
    History(HistoryError),
    NotSnapshotted { path: PathBuf },
    Unsupported { path: PathBuf, reason: &'static str },
}

impl fmt::Display for RollbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git(error) => error.fmt(f),
            Self::History(error) => error.fmt(f),
            Self::NotSnapshotted { path } => {
                write!(f, "No rollback snapshot for {}", path.display())
            }
            Self::Unsupported { path, reason } => {
                write!(f, "Cannot roll back {}: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for RollbackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            Self::History(error) => Some(error),
            _ => None,
        }
    }
}

impl From<GitError> for RollbackError {
    fn from(error: GitError) -> Self {
        Self::Git(error)
    }
}

impl From<HistoryError> for RollbackError {
    fn from(error: HistoryError) -> Self {
        Self::History(error)
    }
}

#[derive(PartialEq, Eq)]
struct Blob {
    mode: String,
    oid: String,
}

struct Pending {
    result: RolledBack,
    index: Option<Blob>,
    worktree_hash: Option<[u8; 32]>,
}

impl Repository {
    /// Roll back selected worktree-relative files, proving all necessary snapshots first.
    pub fn rollback(
        &self,
        history: &HistoryStore,
        paths: &[&Path],
        options: RollbackOptions,
    ) -> Result<Vec<RolledBack>, RollbackError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let status = self.status_for(None)?;
        let head = status
            .head
            .oid
            .ok_or_else(|| unsupported(paths[0], "repository has no commit at HEAD"))?;
        let mut selected = Vec::new();
        let mut seen = BTreeSet::new();
        for &path in paths {
            validate_path(path)?;
            let path: PathBuf = path.components().collect();
            let rename = status.entries.iter().find_map(|entry| match entry {
                Entry::Tracked {
                    path: new,
                    orig_path: Some(old),
                    index: Change::Renamed,
                    ..
                } if &path == new || &path == old => Some((old.clone(), new.clone())),
                _ => None,
            });
            let (old, path) = rename.map_or((None, path), |(old, new)| (Some(old), new));
            let renamed = old.is_some();
            for path in [old, Some(path)].into_iter().flatten() {
                if seen.insert(path.clone()) {
                    selected.push((path, renamed));
                }
            }
        }

        let mut pending = Vec::new();
        for (path, renamed) in &selected {
            let entry = status.entries.iter().find(|entry| match entry {
                Entry::Tracked { path: name, .. }
                | Entry::Untracked { path: name }
                | Entry::Conflicted { path: name, .. } => name == path,
            });
            let mut result = RolledBack {
                path: path.to_owned(),
                action: RollbackAction::Skipped,
                snapshot: None,
                index_snapshot: None,
            };
            if matches!(entry, Some(Entry::Conflicted { .. })) {
                return Err(GitError::UnresolvedConflicts {
                    paths: vec![path.to_owned()],
                }
                .into());
            }
            let present = self.regular_file(path)?.is_some();
            let changed = *renamed || matches!(entry, Some(Entry::Tracked { .. }));
            let (base, index) = if changed {
                (self.head_blob(&head, path)?, self.index_blob(path)?)
            } else {
                (None, None)
            };
            if [&base, &index]
                .into_iter()
                .flatten()
                .any(|blob| !blob.is_regular())
                || matches!(
                    entry,
                    Some(
                        Entry::Tracked {
                            index: Change::TypeChanged,
                            ..
                        } | Entry::Tracked {
                            worktree: Change::TypeChanged,
                            ..
                        }
                    )
                )
            {
                return Err(unsupported(path, "requires a regular file"));
            }
            if changed && self.mode_only(path, base.as_ref(), index.as_ref(), entry)? {
                return Err(unsupported(path, "mode-only change"));
            }
            result.action = if changed && base.is_some() {
                if present {
                    RollbackAction::Restored
                } else {
                    RollbackAction::Recreated
                }
            } else if changed && index.is_some() {
                if options.delete_added {
                    RollbackAction::Deleted
                } else {
                    RollbackAction::Unstaged
                }
            } else if options.delete_untracked && matches!(entry, Some(Entry::Untracked { .. })) {
                RollbackAction::Deleted
            } else {
                RollbackAction::Skipped
            };
            let mut worktree_hash = None;
            if !matches!(
                result.action,
                RollbackAction::Skipped | RollbackAction::Unstaged
            ) {
                let bytes = self.worktree_bytes(path)?;
                if bytes.is_some() != present {
                    return Err(not_snapshotted(path));
                }
                let absolute = self.worktree.join(path);
                if let Some(index) = &index
                    && base.as_ref().is_none_or(|base| base.oid != index.oid)
                {
                    let staged = self.index_bytes(path, index)?;
                    if bytes.as_deref() != Some(&staged) {
                        result.index_snapshot = Some(snapshot(history, path, &absolute, &staged)?);
                    }
                }
                if let Some(bytes) = bytes {
                    result.snapshot = Some(snapshot(history, path, &absolute, &bytes)?);
                    worktree_hash = Some(Sha256::digest(&bytes).into());
                }
            }
            pending.push(Pending {
                result,
                index,
                worktree_hash,
            });
        }

        for item in &pending {
            self.apply_rollback(&head, item)?;
        }
        Ok(pending.into_iter().map(|item| item.result).collect())
    }

    fn apply_rollback(&self, head: &str, item: &Pending) -> Result<(), RollbackError> {
        let path = &item.result.path;
        let action = item.result.action;
        if action == RollbackAction::Skipped {
            return Ok(());
        }
        if self.index_blob(path)? != item.index
            || (action != RollbackAction::Unstaged
                && self.worktree_hash(path)? != item.worktree_hash)
        {
            return Err(not_snapshotted(path));
        }
        match action {
            RollbackAction::Restored | RollbackAction::Recreated => {
                self.git.invoke(
                    &[
                        "restore".into(),
                        format!("--source={head}").into(),
                        "--staged".into(),
                        "--worktree".into(),
                        "--".into(),
                        self.pathspec(path),
                    ],
                    &[],
                    Mode::Write,
                    None,
                )?;
            }
            RollbackAction::Unstaged => self.unstage(&[path])?,
            RollbackAction::Deleted => {
                let remove = || -> Result<(), RollbackError> {
                    if item.worktree_hash.is_some() {
                        fs::remove_file(self.worktree.join(path)).map_err(HistoryError::from)?;
                    }
                    Ok(())
                };
                if let Some(index) = &item.index {
                    // Force is needed for a staged version distinct from both HEAD and the
                    // worktree. A local-history copy has already been proved for that version.
                    self.git.invoke(
                        &[
                            "rm".into(),
                            "--cached".into(),
                            "-f".into(),
                            "-q".into(),
                            "--".into(),
                            self.pathspec(path),
                        ],
                        &[],
                        Mode::Write,
                        None,
                    )?;
                    let removed = self.worktree_hash(path).and_then(|hash| {
                        if hash != item.worktree_hash {
                            return Err(not_snapshotted(path));
                        }
                        remove()
                    });
                    if let Err(error) = removed {
                        self.restore_index_blob(path, index)?;
                        return Err(error);
                    }
                } else {
                    remove()?;
                }
            }
            RollbackAction::Skipped => {}
        }
        Ok(())
    }

    fn mode_only(
        &self,
        path: &Path,
        base: Option<&Blob>,
        index: Option<&Blob>,
        entry: Option<&Entry>,
    ) -> Result<bool, GitError> {
        let mode_only_in_index = matches!((base, index), (Some(base), Some(index))
            if base.oid == index.oid && base.mode != index.mode);
        if (base == index || mode_only_in_index)
            && matches!(
                entry,
                Some(Entry::Tracked {
                    worktree: Change::Modified,
                    ..
                })
            )
        {
            return Ok(self
                .diff(DiffTarget::WorktreeVsIndex, Some(path))?
                .iter()
                .any(|file| file.change == FileChange::ModeOnly));
        }
        Ok(mode_only_in_index)
    }

    fn head_blob(&self, head: &str, path: &Path) -> Result<Option<Blob>, GitError> {
        let output = self.git.invoke(
            &[
                "ls-tree".into(),
                "--full-tree".into(),
                "-z".into(),
                head.into(),
                "--".into(),
                path.as_os_str().to_owned(),
            ],
            &[],
            Mode::Read,
            None,
        )?;
        Blob::parse(&output, path, false)
    }

    fn index_blob(&self, path: &Path) -> Result<Option<Blob>, GitError> {
        let output = self.git.invoke(
            &[
                "ls-files".into(),
                "--stage".into(),
                "--full-name".into(),
                "-z".into(),
                "--".into(),
                self.pathspec(path),
            ],
            &[],
            Mode::Read,
            None,
        )?;
        Blob::parse(&output, path, true)
    }

    fn index_bytes(&self, path: &Path, blob: &Blob) -> Result<Vec<u8>, RollbackError> {
        let cat = |operation| {
            self.git.invoke(
                &["cat-file", operation, &blob.oid].map(OsString::from),
                &[],
                Mode::Read,
                None,
            )
        };
        let size = cat("-s")?;
        let size = String::from_utf8_lossy(&size)
            .trim()
            .parse::<u64>()
            .map_err(|_| GitError::Parse("invalid index blob size".into()))?;
        if size > HISTORY_LIMIT {
            return Err(not_snapshotted(path));
        }
        Ok(cat("blob")?)
    }

    fn restore_index_blob(&self, path: &Path, blob: &Blob) -> Result<(), GitError> {
        self.git.invoke(
            &[
                "update-index".into(),
                "--cacheinfo".into(),
                blob.mode.clone().into(),
                blob.oid.clone().into(),
                path.as_os_str().to_owned(),
            ],
            &[],
            Mode::Write,
            None,
        )?;
        Ok(())
    }

    fn regular_file(&self, path: &Path) -> Result<Option<fs::Metadata>, RollbackError> {
        let mut relative = PathBuf::new();
        for component in path.components() {
            relative.push(component);
            let metadata = match fs::symlink_metadata(self.worktree.join(&relative)) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(HistoryError::from(error).into()),
            };
            if relative == path && metadata.is_file() {
                return Ok(Some(metadata));
            }
            if relative == path || !metadata.is_dir() {
                return Err(unsupported(
                    path,
                    "requires a regular file with real directories",
                ));
            }
        }
        Ok(None)
    }

    fn worktree_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, RollbackError> {
        if self.regular_file(path)?.is_none() {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        fs::File::open(self.worktree.join(path))
            .and_then(|file| file.take(HISTORY_LIMIT + 1).read_to_end(&mut bytes))
            .map_err(HistoryError::from)?;
        if bytes.len() as u64 > HISTORY_LIMIT {
            return Err(not_snapshotted(path));
        }
        Ok(Some(bytes))
    }

    fn worktree_hash(&self, path: &Path) -> Result<Option<[u8; 32]>, RollbackError> {
        Ok(self
            .worktree_bytes(path)?
            .map(|bytes| Sha256::digest(bytes).into()))
    }
}

impl Blob {
    fn is_regular(&self) -> bool {
        matches!(self.mode.as_str(), "100644" | "100755")
    }

    fn parse(output: &[u8], path: &Path, index: bool) -> Result<Option<Self>, GitError> {
        for record in output
            .split(|&byte| byte == 0)
            .filter(|record| !record.is_empty())
        {
            let Some(tab) = record.iter().position(|&byte| byte == b'\t') else {
                return Err(GitError::Parse("missing Git entry path".into()));
            };
            if &record[tab + 1..] != path.as_os_str().as_encoded_bytes() {
                continue;
            }
            let fields = std::str::from_utf8(&record[..tab])
                .map_err(|_| GitError::Parse("invalid Git entry".into()))?;
            let fields: Vec<_> = fields.split(' ').collect();
            let (mode, oid) = match (index, fields.as_slice()) {
                (true, [mode, oid, "0"]) | (false, [mode, _, oid]) => (mode, oid),
                (true, [_, _, _]) => {
                    return Err(GitError::UnresolvedConflicts {
                        paths: vec![path.to_owned()],
                    });
                }
                _ => return Err(GitError::Parse("invalid Git entry fields".into())),
            };
            return Ok(Some(Self {
                mode: (*mode).into(),
                oid: (*oid).into(),
            }));
        }
        Ok(None)
    }
}

fn validate_path(path: &Path) -> Result<(), RollbackError> {
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(unsupported(path, "choose a worktree-relative file"));
    }
    Ok(())
}

fn unsupported(path: &Path, reason: &'static str) -> RollbackError {
    RollbackError::Unsupported {
        path: path.to_owned(),
        reason,
    }
}

fn not_snapshotted(path: &Path) -> RollbackError {
    RollbackError::NotSnapshotted {
        path: path.to_owned(),
    }
}

fn snapshot(
    history: &HistoryStore,
    path: &Path,
    absolute: &Path,
    bytes: &[u8],
) -> Result<Revision, RollbackError> {
    if let Some(revision) = history.record(absolute, bytes)? {
        return Ok(revision);
    }
    if let Some(revision) = history.revisions(absolute)?.first()
        && history.content(absolute, revision.id)? == bytes
    {
        return Ok(*revision);
    }
    Err(not_snapshotted(path))
}
