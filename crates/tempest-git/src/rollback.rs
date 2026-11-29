use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};
use tempest_diff::{FileChange, FileDiff, PatchBase, emit_hunks};
use tempest_history::{HistoryError, HistoryStore, Revision};
use tempest_project::atomic;

use crate::{
    Change, DiffTarget, Entry, GitError, Repository, invoke::Mode, log::valid_oid, path_from_bytes,
};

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
    HunksReverted,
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
    unstaged_worktree_oid: Option<String>,
}

impl Repository {
    /// Reverse selected zero-based hunks from the displayed worktree-versus-HEAD diff.
    pub fn rollback_hunks(
        &self,
        history: &HistoryStore,
        file: &FileDiff,
        hunks: &[usize],
    ) -> Result<RolledBack, RollbackError> {
        self.rollback_hunks_with_publication(history, file, hunks, |_, _, _| || {})
    }

    /// Prepare a receipt for the exact worktree bytes, then acknowledge a verified rollback.
    pub fn rollback_hunks_with_publication<F: FnOnce()>(
        &self,
        history: &HistoryStore,
        file: &FileDiff,
        hunks: &[usize],
        prepare: impl FnOnce(&Path, &[u8], Revision) -> F,
    ) -> Result<RolledBack, RollbackError> {
        let path = file
            .new_path
            .as_ref()
            .or(file.old_path.as_ref())
            .ok_or_else(|| unsupported(Path::new(""), "missing diff path"))?;
        let path =
            path_from_bytes(path.clone()).map_err(|error| GitError::Parse(error.to_string()))?;
        validate_path(&path)?;
        if file.old_path != file.new_path
            || file.change != FileChange::Modified
            || file.binary
            || file.mode_changed
            || file
                .header
                .split(|&byte| byte == b'\n')
                .any(|line| line.starts_with(b"index ") && line.ends_with(b" 120000"))
        {
            return Err(unsupported(
                &path,
                "requires a modified regular text file with unchanged mode",
            ));
        }
        let patch = emit_hunks(file, hunks, PatchBase::New)
            .ok_or_else(|| unsupported(&path, "invalid hunk selection"))?;
        let metadata = self.regular_file(&path)?.ok_or(GitError::StalePatch)?;
        let status = self.status_for(Some(&self.worktree.join(&path)))?;
        if status.head.oid.is_none() {
            return Err(unsupported(&path, "repository has no commit at HEAD"));
        }
        let staged = match status.entries.as_slice() {
            [
                Entry::Tracked {
                    index: Change::Unmodified,
                    worktree: Change::Modified,
                    ..
                },
            ] => false,
            [
                Entry::Tracked {
                    index: Change::Modified,
                    worktree: Change::Unmodified,
                    ..
                },
            ] => true,
            [
                Entry::Tracked {
                    index: Change::Modified,
                    worktree: Change::Modified,
                    ..
                },
            ] => {
                return Err(unsupported(&path, "staged and unstaged changes differ"));
            }
            [Entry::Conflicted { .. }] => {
                return Err(GitError::UnresolvedConflicts { paths: vec![path] }.into());
            }
            _ => return Err(GitError::StalePatch.into()),
        };
        let index = self.index_blob(&path)?.ok_or(GitError::StalePatch)?;
        if !index.is_regular() {
            return Err(unsupported(&path, "requires a regular file in the index"));
        }
        let absolute = self.worktree.join(&path);
        let before = self.worktree_bytes(&path)?.ok_or(GitError::StalePatch)?;
        // Git may relocate a hunk if its context repeats elsewhere. Also check that
        // the supplied diff still identifies the same change before applying it.
        if self.diff(DiffTarget::WorktreeVsHead, Some(&path))? != std::slice::from_ref(file) {
            return Err(GitError::StalePatch.into());
        }
        let revision = snapshot(history, &path, &absolute, &before)?;
        let permissions = metadata.permissions();

        let scratch = tempfile::Builder::new()
            .prefix("tempest-rollback-")
            .tempdir()
            .map_err(HistoryError::from)?;
        let scratch_root = scratch.path().canonicalize().map_err(HistoryError::from)?;
        if scratch_root.starts_with(&self.worktree) {
            return Err(unsupported(
                &path,
                "scratch directory must be outside the worktree",
            ));
        }
        let scratch_worktree = scratch_root.join("worktree");
        let scratch_file = scratch_worktree.join(&path);
        fs::create_dir_all(scratch_file.parent().expect("file has a scratch parent"))
            .and_then(|()| fs::write(&scratch_file, &before))
            .and_then(|()| fs::set_permissions(&scratch_file, permissions.clone()))
            .map_err(HistoryError::from)?;
        let mut scratch_args = vec![
            "-C".into(),
            scratch_worktree.as_os_str().into(),
            "--git-dir".into(),
            self.git_dir()?.into_os_string(),
            "--work-tree".into(),
            scratch_worktree.into_os_string(),
        ];
        scratch_args.extend(reverse_patch_args(false));
        let scratch_index = scratch_root.join("index");
        self.apply_reverse_patch(
            &scratch_args,
            &patch,
            Mode::Read,
            &[("GIT_INDEX_FILE", scratch_index.as_os_str())],
        )?;
        let expected = fs::read(&scratch_file).map_err(HistoryError::from)?;
        let expected_oid = if staged {
            let mut filter_path = OsString::from("--path=");
            filter_path.push(&path);
            let output = self.git.invoke(
                &["hash-object".into(), filter_path, "--stdin".into()],
                &expected,
                Mode::Read,
                None,
            )?;
            String::from_utf8(output).map_err(|error| GitError::Parse(error.to_string()))?
        } else {
            index.oid.clone()
        };
        if self.index_blob(&path)?.as_ref() != Some(&index)
            || self.worktree_bytes(&path)?.as_deref() != Some(&before)
        {
            return Err(GitError::StalePatch.into());
        }

        let published = prepare(&absolute, &expected, revision);
        let applied =
            self.apply_reverse_patch(&reverse_patch_args(staged), &patch, Mode::Write, &[]);
        let after = self
            .regular_file(&path)
            .and_then(|metadata| match metadata {
                Some(_) => read_bytes(&absolute, (before.len().max(expected.len()) as u64) + 1)
                    .map(Some)
                    .map_err(RollbackError::from),
                None => Ok(None),
            });
        let after_index = self.index_blob(&path);
        let verified = applied.map_err(RollbackError::from).and_then(|()| {
            if after
                .as_ref()
                .is_ok_and(|bytes| bytes.as_deref() == Some(&expected))
                && after_index.as_ref().is_ok_and(|blob| {
                    blob.as_ref().is_some_and(|blob| {
                        blob.oid == expected_oid.trim_end() && blob.mode == index.mode
                    })
                })
            {
                return Ok(());
            }
            Err(GitError::Failed {
                code: None,
                stderr: "reverse patch left unexpected worktree or index contents".into(),
            }
            .into())
        });
        if let Err(error) = verified {
            let mut unexpected_revision = None;
            let restored_file = (|| -> Result<(), RollbackError> {
                let current = self.worktree_bytes(&path)?;
                if current.as_deref() == Some(&before) {
                    return Ok(());
                }
                if let Some(bytes) = &current
                    && bytes != &expected
                {
                    unexpected_revision = Some(snapshot(history, &path, &absolute, bytes)?);
                }
                if self.worktree_bytes(&path)? != current {
                    return Err(GitError::StalePatch.into());
                }
                atomic::write(&absolute, &before)
                    .and_then(|()| fs::set_permissions(&absolute, permissions))
                    .map_err(|error| HistoryError::from(error).into())
            })();
            let restored_index = if after_index
                .as_ref()
                .is_ok_and(|blob| blob.as_ref() == Some(&index))
            {
                Ok(())
            } else {
                self.restore_index_blob(&path, &index)
            };
            if restored_file.is_ok()
                && restored_index.is_ok()
                && (unexpected_revision.is_none()
                    || matches!(error, RollbackError::Git(GitError::StalePatch)))
            {
                return Err(error);
            }
            let (code, mut stderr) = match error {
                RollbackError::Git(GitError::Failed { code, stderr }) => (code, stderr),
                error => (None, error.to_string()),
            };
            if let Some(revision) = unexpected_revision {
                use std::fmt::Write as _;
                write!(
                    stderr,
                    "; unexpected worktree bytes saved to Local History revision {}",
                    revision.id
                )
                .expect("writing to a string is infallible");
            }
            let failures = restored_file
                .err()
                .map(|error| error.to_string())
                .into_iter()
                .chain(restored_index.err().map(|error| error.to_string()))
                .collect::<Vec<_>>()
                .join(", ");
            if !failures.is_empty() {
                stderr.push_str("; could not restore pre-apply state: ");
                stderr.push_str(&failures);
            }
            return Err(GitError::Failed { code, stderr }.into());
        }
        published();
        Ok(RolledBack {
            path,
            action: RollbackAction::HunksReverted,
            snapshot: Some(revision),
            index_snapshot: None,
        })
    }

    fn apply_reverse_patch(
        &self,
        args: &[OsString],
        patch: &[u8],
        mode: Mode,
        env: &[(&str, &OsStr)],
    ) -> Result<(), GitError> {
        match self.git.invoke_with_env(args, patch, mode, None, env) {
            Err(GitError::Failed { stderr, .. })
                if stderr.contains("patch does not apply")
                    || stderr.contains("does not match index") =>
            {
                Err(GitError::StalePatch)
            }
            result => result.map(|_| ()),
        }
    }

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
            let mut unstaged_worktree_oid = None;
            if result.action == RollbackAction::Unstaged {
                let index = index.as_ref().expect("unstaging requires an index blob");
                unstaged_worktree_oid = self.worktree_blob_oid(path)?;
                if unstaged_worktree_oid.is_some() != present {
                    return Err(not_snapshotted(path));
                }
                if unstaged_worktree_oid.as_deref() != Some(&index.oid) {
                    let staged = self.index_bytes(path, index)?;
                    result.index_snapshot =
                        Some(snapshot(history, path, &self.worktree.join(path), &staged)?);
                }
            } else if result.action != RollbackAction::Skipped {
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
                unstaged_worktree_oid,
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
        if self.index_blob(path)? != item.index {
            return Err(not_snapshotted(path));
        }
        let worktree_matches = if action == RollbackAction::Unstaged {
            self.worktree_blob_oid(path)? == item.unstaged_worktree_oid
        } else {
            self.worktree_hash(path)? == item.worktree_hash
        };
        if !worktree_matches {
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
            RollbackAction::Skipped | RollbackAction::HunksReverted => {
                unreachable!("whole-file rollback action")
            }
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
        let bytes = read_bytes(&self.worktree.join(path), HISTORY_LIMIT + 1)?;
        if bytes.len() as u64 > HISTORY_LIMIT {
            return Err(not_snapshotted(path));
        }
        Ok(Some(bytes))
    }

    fn worktree_blob_oid(&self, path: &Path) -> Result<Option<String>, RollbackError> {
        if self.regular_file(path)?.is_none() {
            return Ok(None);
        }
        // Unstaging leaves the working file in place, even above the history limit.
        let output = self.git.invoke(
            &[
                "hash-object".into(),
                "--no-filters".into(),
                "--".into(),
                self.worktree.join(path).into_os_string(),
            ],
            &[],
            Mode::Read,
            None,
        )?;
        let text = String::from_utf8_lossy(&output);
        let oid = text.trim_end_matches('\n');
        if !valid_oid(oid) {
            return Err(GitError::Parse("invalid worktree blob ID".into()).into());
        }
        Ok(Some(oid.to_owned()))
    }

    fn worktree_hash(&self, path: &Path) -> Result<Option<[u8; 32]>, RollbackError> {
        Ok(self
            .worktree_bytes(path)?
            .map(|bytes| Sha256::digest(bytes).into()))
    }
}

fn reverse_patch_args(staged: bool) -> Vec<OsString> {
    let mut args = ["apply", "--reverse", "--whitespace=nowarn"]
        .map(OsString::from)
        .to_vec();
    if staged {
        args.push("--index".into());
    }
    args.push("-".into());
    args
}

fn read_bytes(path: &Path, limit: u64) -> Result<Vec<u8>, HistoryError> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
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
