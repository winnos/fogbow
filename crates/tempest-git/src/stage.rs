use std::{ffi::OsString, path::Path};

use crate::{GitError, Repository, invoke::Mode};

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
