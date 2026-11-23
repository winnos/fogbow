use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use tempest_process::{ProcessError, find_executable};
use tempest_project::TrustStore;

use crate::{
    Discovered, GitError,
    invoke::{Git, Mode},
    path_from_bytes,
};

pub struct Repository {
    pub(crate) git: Git,
    pub(crate) worktree: PathBuf,
}

impl Repository {
    pub fn open(
        found: Discovered,
        project_root: &Path,
        trust: &TrustStore,
        path_env: &OsStr,
    ) -> Result<Self, GitError> {
        Self::open_inner(
            found,
            project_root,
            trust,
            path_env,
            #[cfg(test)]
            Vec::new(),
        )
    }

    pub(crate) fn open_inner(
        found: Discovered,
        project_root: &Path,
        trust: &TrustStore,
        path_env: &OsStr,
        #[cfg(test)] extra_env: Vec<(OsString, OsString)>,
    ) -> Result<Self, GitError> {
        let project_root = project_root
            .canonicalize()
            .map_err(|_| GitError::Untrusted)?;
        if !trust.is_trusted(&project_root) {
            return Err(GitError::Untrusted);
        }
        let cwd = canonicalize(&found.worktree)?;
        if !project_root.starts_with(&cwd) && !cwd.starts_with(&project_root) {
            return Err(GitError::OutsideProject);
        }
        if !trust.is_trusted(&cwd) {
            return Err(GitError::UntrustedWorktree(cwd));
        }
        let program = find_executable(OsStr::new("git"), path_env).ok_or(GitError::GitNotFound)?;
        let mut git = Git {
            program,
            worktree: cwd.clone(),
            cwd,
            project_root,
            trust_directory: canonicalize(trust.directory())?,
            path_env: path_env.to_owned(),
            #[cfg(test)]
            extra_env,
        };
        let output = git.invoke(
            &["rev-parse", "--show-toplevel", "--absolute-git-dir"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let worktree = reported_worktree(&output, &canonicalize(&found.git_dir)?)?;
        if !git.project_root.starts_with(&worktree) {
            return Err(GitError::OutsideProject);
        }
        if !TrustStore::load(trust.directory()).is_trusted(&worktree) {
            return Err(GitError::UntrustedWorktree(worktree));
        }
        git.worktree = worktree.clone();
        Ok(Self { git, worktree })
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub(crate) fn project_pathspec(&self) -> Option<&Path> {
        if self.git.cwd != self.worktree {
            // With core.worktree, cwd still needs to locate the .git marker.
            // An absolute pathspec keeps the query anchored to the project.
            return Some(&self.git.project_root);
        }
        let relative = self.git.project_root.strip_prefix(&self.worktree).ok()?;
        (!relative.as_os_str().is_empty()).then_some(relative)
    }

    pub(crate) fn pathspec(&self, path: &Path) -> OsString {
        if self.git.cwd == self.worktree || path.as_os_str().is_empty() {
            path.as_os_str().to_owned()
        } else {
            self.worktree.join(path).into_os_string()
        }
    }
}

fn canonicalize(path: &Path) -> Result<PathBuf, GitError> {
    path.canonicalize()
        .map_err(|error| GitError::Process(ProcessError::Io(error)))
}

fn reported_worktree(output: &[u8], git_dir: &Path) -> Result<PathBuf, GitError> {
    // rev-parse prints raw paths, which may themselves contain newlines. Find
    // the separator by matching the reported gitdir to the discovered marker.
    let output = output.strip_suffix(b"\n").unwrap_or(output);
    for (index, _) in output
        .iter()
        .enumerate()
        .filter(|&(_, byte)| *byte == b'\n')
    {
        let Ok(reported_dir) = path_from_bytes(output[index + 1..].to_vec()) else {
            continue;
        };
        if reported_dir.is_absolute()
            && reported_dir
                .canonicalize()
                .is_ok_and(|path| path == git_dir)
        {
            let worktree = path_from_bytes(output[..index].to_vec())
                .map_err(|error| GitError::Parse(error.to_string()))?;
            if worktree.is_absolute() {
                return canonicalize(&worktree);
            }
        }
    }
    Err(GitError::Parse("unexpected repository paths".into()))
}
