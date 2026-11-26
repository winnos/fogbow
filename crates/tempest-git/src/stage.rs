use std::{ffi::OsString, path::Path};

use tempest_diff::{FileChange, FileDiff, PatchBase, emit_lines, emit_single_hunk};

use crate::{GitError, Repository, invoke::Mode, path_from_bytes};

impl Repository {
    /// Stage tracked changes, deletions and new files at the supplied literal paths.
    /// Paths can be worktree-relative or absolute. An empty list is a no-op.
    pub fn stage(&self, paths: &[&Path]) -> Result<(), GitError> {
        self.update_index(&["add", "-A"], paths)
    }

    /// Unstage the supplied worktree-relative or absolute paths, preserving the
    /// working files. Pass both paths of a rename, including its original path.
    /// An empty list is a no-op.
    pub fn unstage(&self, paths: &[&Path]) -> Result<(), GitError> {
        self.update_index(&["reset", "-q"], paths)
    }

    /// Stage one hunk from a worktree-versus-index diff of a modified file.
    pub fn stage_hunk(&self, file: &FileDiff, hunk: usize) -> Result<(), GitError> {
        self.apply_hunk(
            file,
            PatchBase::Old,
            emit_single_hunk(file, hunk, PatchBase::Old),
            false,
        )
    }

    /// Unstage one hunk from an index-versus-HEAD diff of a modified file.
    pub fn unstage_hunk(&self, file: &FileDiff, hunk: usize) -> Result<(), GitError> {
        self.apply_hunk(
            file,
            PatchBase::New,
            emit_single_hunk(file, hunk, PatchBase::New),
            false,
        )
    }

    /// Stage the selected hunk lines from a worktree-versus-index diff.
    pub fn stage_lines(
        &self,
        file: &FileDiff,
        hunk: usize,
        lines: &[usize],
    ) -> Result<(), GitError> {
        self.apply_hunk(
            file,
            PatchBase::Old,
            emit_lines(file, hunk, lines, PatchBase::Old),
            true,
        )
    }

    /// Unstage the selected hunk lines from an index-versus-HEAD diff.
    pub fn unstage_lines(
        &self,
        file: &FileDiff,
        hunk: usize,
        lines: &[usize],
    ) -> Result<(), GitError> {
        self.apply_hunk(
            file,
            PatchBase::New,
            emit_lines(file, hunk, lines, PatchBase::New),
            true,
        )
    }

    fn apply_hunk(
        &self,
        file: &FileDiff,
        base: PatchBase,
        patch: Option<Vec<u8>>,
        allow_no_context: bool,
    ) -> Result<(), GitError> {
        if file.change != FileChange::Modified || file.binary || file.mode_changed {
            return Err(GitError::HunkUnsupported(
                "requires a modified text file with unchanged mode",
            ));
        }
        let patch = patch.ok_or(GitError::HunkUnsupported(if allow_no_context {
            "invalid hunk or line selection"
        } else {
            "invalid hunk"
        }))?;
        let path = match (&file.old_path, &file.new_path) {
            (Some(old), Some(new)) if old == new => {
                path_from_bytes(old.clone()).map_err(|error| GitError::Parse(error.to_string()))?
            }
            _ => return Err(GitError::HunkUnsupported("requires a single file path")),
        };
        let (old, new) = patch_blob_ids(&file.header)?;
        let expected = match base {
            PatchBase::Old => old,
            PatchBase::New => new,
        };
        let entries = self.git.invoke(
            &[
                "ls-files".into(),
                "-s".into(),
                "-z".into(),
                "--".into(),
                self.pathspec(&path),
            ],
            &[],
            Mode::Read,
            None,
        )?;
        // ls-files emits one mode/OID/stage tuple per matching index entry.
        // Compare the entire path as well, because a pathspec can match descendants.
        let mut records = entries
            .strip_suffix(b"\0")
            .unwrap_or(&entries)
            .split(|&byte| byte == 0);
        let record = records.next().unwrap_or_default();
        let Some(tab) = record.iter().position(|&byte| byte == b'\t') else {
            return Err(GitError::StalePatch);
        };
        let (metadata, name) = (&record[..tab], &record[tab + 1..]);
        let mut fields = metadata.split(|&byte| byte == b' ');
        let mode = fields.next();
        if name != path.as_os_str().as_encoded_bytes()
            || fields.next() != Some(expected)
            || fields.next() != Some(b"0")
            || records.next().is_some()
        {
            return Err(GitError::StalePatch);
        }
        if !matches!(mode, Some(b"100644" | b"100755")) {
            return Err(GitError::HunkUnsupported("requires a regular file"));
        }

        let mut args = ["apply", "--cached", "--whitespace=nowarn"]
            .map(OsString::from)
            .to_vec();
        if allow_no_context {
            // Partial changes can leave an empty side or no surrounding lines.
            args.push("--unidiff-zero".into());
        }
        if base == PatchBase::New {
            args.push("--reverse".into());
        }
        args.push("-".into());
        match self.git.invoke(&args, &patch, Mode::Write, None) {
            Err(GitError::Failed { stderr, .. })
                if stderr.contains("patch does not apply")
                    || stderr.contains("does not exist in index") =>
            {
                Err(GitError::StalePatch)
            }
            result => result.map(|_| ()),
        }
    }

    fn update_index(&self, command: &[&str], paths: &[&Path]) -> Result<(), GitError> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args: Vec<_> = command.iter().copied().map(OsString::from).collect();
        args.push("--".into());
        args.extend(paths.iter().map(|path| self.pathspec(path)));
        self.git.invoke(&args, &[], Mode::Write, None)?;
        Ok(())
    }
}

fn patch_blob_ids(header: &[u8]) -> Result<(&[u8], &[u8]), GitError> {
    header
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.strip_prefix(b"index "))
        .and_then(|line| line.split(|&byte| byte == b' ').next())
        .and_then(|ids| {
            let separator = ids.windows(2).position(|pair| pair == b"..")?;
            let (old, new) = (&ids[..separator], &ids[separator + 2..]);
            (old.len() == new.len()
                && matches!(old.len(), 40 | 64)
                && old.iter().chain(new).all(u8::is_ascii_hexdigit))
            .then_some((old, new))
        })
        .ok_or(GitError::HunkUnsupported("requires full Git blob IDs"))
}
