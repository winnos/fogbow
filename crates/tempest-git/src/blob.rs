use std::{
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

use tempest_diff::{Hunk, parse_unified};
use tempest_process::ProcessError;

use crate::{Cancel, GitError, Repository, commit::commit_id_error, log::valid_oid};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revision {
    Head,
    Index,
}

impl Repository {
    /// Preview Git hunks for an editor snapshot without writing to the worktree.
    pub fn diff_buffers(&self, old: &[u8], new: &[u8]) -> Result<Vec<Hunk>, GitError> {
        self.diff_buffers_cancellable(old, new, &Cancel::default())
    }

    pub(crate) fn diff_buffers_cancellable(
        &self,
        old: &[u8],
        new: &[u8],
        cancel: &Cancel,
    ) -> Result<Vec<Hunk>, GitError> {
        if old == new {
            return Ok(Vec::new());
        }
        let io_error = |error| GitError::Process(ProcessError::Io(error));
        let directory = tempfile::tempdir().map_err(io_error)?;
        let before = directory.path().join("before");
        let after = directory.path().join("after");
        fs::write(&before, old).map_err(io_error)?;
        fs::write(&after, new).map_err(io_error)?;
        let mut args = [
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-U3",
            "--",
        ]
        .map(OsString::from)
        .to_vec();
        args.extend([before.into_os_string(), after.into_os_string()]);
        let output = self.git.invoke_read_raw(&args, &[], None, Some(cancel))?;
        if !matches!(output.code, Some(0 | 1)) {
            return Err(GitError::Failed {
                code: output.code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            });
        }
        let diffs =
            parse_unified(&output.stdout).map_err(|error| GitError::Parse(error.to_string()))?;
        Ok(diffs.into_iter().flat_map(|file| file.hunks).collect())
    }

    /// Check whether Git applies a named content filter to this path.
    pub fn has_content_filter(&self, path: &Path) -> Result<bool, GitError> {
        self.has_content_filter_cancellable(path, &Cancel::default())
    }

    /// Check the named content filter without leaving a Git child running on cancellation.
    pub fn has_content_filter_cancellable(
        &self,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<bool, GitError> {
        let attributes = self.git.invoke_read(
            &[
                "check-attr".into(),
                "-z".into(),
                "filter".into(),
                "--".into(),
                self.pathspec(path),
            ],
            &[],
            None,
            cancel,
        )?;
        let mut fields = attributes.split(|&byte| byte == 0);
        match (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            (Some(_), Some(b"filter"), Some(value), Some(b""), None) => {
                Ok(!matches!(value, b"unspecified" | b"unset" | b"set" | b""))
            }
            _ => Err(GitError::Parse("invalid filter attribute record".into())),
        }
    }

    /// Read the stored blob at a worktree-relative or absolute path.
    /// An unborn HEAD or an index without a stage-zero entry has no blob.
    pub fn read_blob(&self, revision: Revision, path: &Path) -> Result<Option<Vec<u8>>, GitError> {
        let path = self.blob_path(path)?;
        if path.as_os_str().is_empty() {
            return Ok(None);
        }
        let cancel = &Cancel::default();
        match revision {
            Revision::Head => {
                let Some(oid) = self.resolve_commit_with_cancel("HEAD", Some(cancel))? else {
                    return Ok(None);
                };
                self.read_blob_at(&path, Some(&oid), cancel)
            }
            Revision::Index => self.read_blob_at(&path, None, cancel),
        }
    }

    /// Read a blob at a full commit ID. A path absent from the commit returns `None`.
    pub fn read_commit_blob(&self, oid: &str, path: &Path) -> Result<Option<Vec<u8>>, GitError> {
        self.read_commit_blob_cancellable(oid, path, &Cancel::default())
    }

    /// Read a revision blob without leaving its Git children running after cancellation.
    pub fn read_commit_blob_cancellable(
        &self,
        oid: &str,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Vec<u8>>, GitError> {
        if !valid_oid(oid) {
            return Err(commit_id_error());
        }
        let path = self.blob_path(path)?;
        let commit = self
            .resolve_commit_with_cancel(oid, Some(cancel))?
            .filter(|resolved| resolved.eq_ignore_ascii_case(oid))
            .ok_or_else(commit_id_error)?;
        self.read_blob_at(&path, Some(&commit), cancel)
    }

    pub(crate) fn blob_path(&self, path: &Path) -> Result<PathBuf, GitError> {
        let relative = if path.is_absolute() {
            path.strip_prefix(self.worktree())
                .map_err(|_| GitError::OutsideProject)?
        } else {
            path
        };
        let mut path = PathBuf::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => path.push(part),
                Component::CurDir => {}
                _ => return Err(GitError::OutsideProject),
            }
        }
        Ok(path)
    }

    pub(crate) fn read_blob_at(
        &self,
        path: &Path,
        commit: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Option<Vec<u8>>, GitError> {
        if path.as_os_str().is_empty() {
            return Ok(None);
        }
        let (mut args, pathspec) = match commit {
            Some(oid) => (
                ["ls-tree", "--full-tree", "-z", oid]
                    .map(OsString::from)
                    .to_vec(),
                path.as_os_str().to_owned(),
            ),
            None => (
                ["ls-files", "--stage", "--full-name", "-z"]
                    .map(OsString::from)
                    .to_vec(),
                self.pathspec(path),
            ),
        };
        args.extend(["--".into(), pathspec]);
        let entries = self.git.invoke_read(&args, &[], None, cancel)?;
        for entry in entries
            .split(|&byte| byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let Some(tab) = entry.iter().position(|&byte| byte == b'\t') else {
                return Err(GitError::Parse("missing blob entry path".into()));
            };
            if &entry[tab + 1..] != path.as_os_str().as_encoded_bytes() {
                continue;
            }
            let mut fields = entry[..tab].split(|&byte| byte == b' ');
            let oid = match (
                commit,
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) {
                (Some(_), Some(_), Some(b"blob"), Some(oid), None) => oid,
                (None, Some(mode), Some(oid), Some(b"0"), None)
                    if mode.starts_with(b"100") || mode == b"120000" =>
                {
                    oid
                }
                (_, Some(_), Some(_), Some(_), None) => continue,
                _ => return Err(GitError::Parse("invalid blob entry".into())),
            };
            return self
                .git
                .invoke_read(
                    &["cat-file", "blob", object_id(oid)?].map(OsString::from),
                    &[],
                    None,
                    cancel,
                )
                .map(Some);
        }
        Ok(None)
    }
}

fn object_id(bytes: &[u8]) -> Result<&str, GitError> {
    if matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit) {
        return std::str::from_utf8(bytes).map_err(|error| GitError::Parse(error.to_string()));
    }
    Err(GitError::Parse("invalid blob object ID".into()))
}
