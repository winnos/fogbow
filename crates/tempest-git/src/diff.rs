use std::{ffi::OsString, path::Path};

use tempest_diff::{FileDiff, parse_unified};

use crate::{GitError, Repository, invoke::Mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    WorktreeVsIndex,
    IndexVsHead,
    WorktreeVsHead,
}

impl Repository {
    /// Return Git's patch as hunks, optionally filtered by a worktree-relative
    /// or absolute path. Untracked files and index conflicts are omitted.
    pub fn diff(&self, target: DiffTarget, path: Option<&Path>) -> Result<Vec<FileDiff>, GitError> {
        let mut args = [
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--full-index",
            "--no-relative",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-M",
            "-U3",
        ]
        .map(OsString::from)
        .to_vec();
        if matches!(target, DiffTarget::IndexVsHead) {
            args.push("--cached".into());
        }
        if !matches!(target, DiffTarget::WorktreeVsIndex) {
            args.push(self.head_tree()?);
        }
        args.push("--".into());
        if let Some(path) = path.or_else(|| self.project_pathspec()) {
            args.push(self.pathspec(path));
        }

        let mut output = self.git.invoke(&args, &[], Mode::Read, None)?;
        if target != DiffTarget::WorktreeVsHead {
            omit_unmerged_patches(&mut output);
        }
        parse_unified(&output).map_err(|error| GitError::Parse(error.to_string()))
    }

    fn head_tree(&self) -> Result<OsString, GitError> {
        let head = self.git.invoke_raw(
            &["rev-parse", "--verify", "--quiet", "HEAD"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let oid = match head.code {
            Some(0) => head.stdout,
            Some(1) => self.git.invoke(
                &["hash-object", "-t", "tree", "--stdin"].map(OsString::from),
                &[],
                Mode::Read,
                None,
            )?,
            code => {
                return Err(GitError::Failed {
                    code,
                    stderr: String::from_utf8_lossy(&head.stderr).into_owned(),
                });
            }
        };
        let oid = oid.strip_suffix(b"\n").unwrap_or(&oid);
        if oid.is_empty() || !oid.iter().all(u8::is_ascii_hexdigit) {
            return Err(GitError::Parse("invalid HEAD tree or commit ID".into()));
        }
        Ok(String::from_utf8_lossy(oid).into_owned().into())
    }
}

// Git mixes combined worktree patches and cached unmerged notices into
// ordinary patches. Hunk lines carry a prefix, so these markers occur
// only outside ordinary hunks.
fn omit_unmerged_patches(output: &mut Vec<u8>) {
    let mut offset = 0;
    let mut combined = false;
    let mut start = 0;
    while start < output.len() {
        let line = output[start..]
            .split_inclusive(|&byte| byte == b'\n')
            .next()
            .unwrap();
        let end = start + line.len();
        if line.starts_with(b"diff --") {
            combined = line.starts_with(b"diff --cc ") || line.starts_with(b"diff --combined ");
        }
        if !combined && !line.starts_with(b"* Unmerged path ") {
            output.copy_within(start..end, offset);
            offset += end - start;
        }
        start = end;
    }
    output.truncate(offset);
}
