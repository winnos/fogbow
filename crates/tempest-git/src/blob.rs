use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

use crate::{GitError, Repository, invoke::Mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revision {
    Head,
    Index,
}

impl Repository {
    /// Check whether Git applies a named content filter to this path.
    pub fn has_content_filter(&self, path: &Path) -> Result<bool, GitError> {
        let attributes = self.git.invoke(
            &[
                "check-attr".into(),
                "-z".into(),
                "filter".into(),
                "--".into(),
                self.pathspec(path),
            ],
            &[],
            Mode::Read,
            None,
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
        if path.as_os_str().is_empty() {
            return Ok(None);
        }

        let (mut args, pathspec) = match revision {
            Revision::Head => {
                let head = self.git.invoke_raw(
                    &["rev-parse", "--verify", "--quiet", "HEAD"].map(OsString::from),
                    &[],
                    Mode::Read,
                    None,
                )?;
                let oid = match head.code {
                    Some(0) => object_id(head.stdout.strip_suffix(b"\n").unwrap_or(&head.stdout))?,
                    Some(1) => return Ok(None),
                    code => {
                        return Err(GitError::Failed {
                            code,
                            stderr: String::from_utf8_lossy(&head.stderr).into_owned(),
                        });
                    }
                };
                (
                    ["ls-tree", "--full-tree", "-z", oid]
                        .map(OsString::from)
                        .to_vec(),
                    path.as_os_str().to_owned(),
                )
            }
            Revision::Index => (
                ["ls-files", "--stage", "--full-name", "-z"]
                    .map(OsString::from)
                    .to_vec(),
                self.pathspec(&path),
            ),
        };
        args.extend(["--".into(), pathspec]);
        let entries = self.git.invoke(&args, &[], Mode::Read, None)?;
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
                revision,
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) {
                (Revision::Head, Some(_), Some(b"blob"), Some(oid), None) => oid,
                (Revision::Index, Some(mode), Some(oid), Some(b"0"), None)
                    if mode.starts_with(b"100") || mode == b"120000" =>
                {
                    oid
                }
                (_, Some(_), Some(_), Some(_), None) => continue,
                _ => return Err(GitError::Parse("invalid blob entry".into())),
            };
            return self
                .git
                .invoke(
                    &["cat-file", "blob", object_id(oid)?].map(OsString::from),
                    &[],
                    Mode::Read,
                    None,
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
