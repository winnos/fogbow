use std::{ffi::OsString, time::Duration};

use crate::{GitError, Repository, invoke::Mode, log::valid_oid};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub oid: String,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    pub remote: String,
    pub name: String,
    pub oid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    NotMerged,
}

impl Repository {
    /// List local branches. A detached HEAD marks no branch as current.
    pub fn branches(&self) -> Result<Vec<Branch>, GitError> {
        let args = [
            "for-each-ref",
            "--format=%(refname:lstrip=2)%00%(objectname)%00%(HEAD)",
            "refs/heads/",
        ]
        .map(OsString::from);
        let output = self.git.invoke(&args, &[], Mode::Read, None)?;
        let text = String::from_utf8(output).map_err(|error| GitError::Parse(error.to_string()))?;
        text.lines().map(parse_branch).collect()
    }

    /// List remote-tracking refs, omitting symbolic aliases such as origin/HEAD.
    pub fn remote_branches(&self) -> Result<Vec<RemoteBranch>, GitError> {
        let args = [
            "for-each-ref",
            "--format=%(refname:lstrip=2)%00%(objectname)%00%(symref)",
            "refs/remotes/",
        ]
        .map(OsString::from);
        let output = self.git.invoke(&args, &[], Mode::Read, None)?;
        let text = String::from_utf8(output).map_err(|error| GitError::Parse(error.to_string()))?;
        let remotes = self.remotes()?;
        let mut branches = Vec::new();
        for line in text.lines() {
            let Some((reference, fields)) = line.split_once('\0') else {
                return Err(GitError::Parse("invalid remote branch record".into()));
            };
            let Some((oid, symref)) = fields.split_once('\0') else {
                return Err(GitError::Parse("invalid remote branch record".into()));
            };
            if !symref.is_empty() {
                continue;
            }
            // Remote names can themselves contain slashes.
            let pair = remotes
                .iter()
                .filter_map(|remote| {
                    let name = reference.strip_prefix(remote)?.strip_prefix('/')?;
                    Some((remote.as_str(), name))
                })
                .max_by_key(|(remote, _)| remote.len())
                .or_else(|| reference.split_once('/'));
            let Some((remote, name)) = pair else { continue };
            if !valid_oid(oid) || remote.is_empty() || name.is_empty() {
                return Err(GitError::Parse("invalid remote branch record".into()));
            }
            branches.push(RemoteBranch {
                remote: remote.into(),
                name: name.into(),
                oid: oid.into(),
            });
        }
        Ok(branches)
    }

    /// Validate a literal local branch name, including Git's branch-specific rules.
    pub fn check_branch_name(&self, name: &str) -> Result<bool, GitError> {
        if name.is_empty() || name.starts_with('-') || name.contains('\0') {
            return Ok(false);
        }
        let args = ["check-ref-format", "--branch", name].map(OsString::from);
        match self.git.invoke(&args, &[], Mode::Read, None) {
            Ok(output) => Ok(output.strip_suffix(b"\n") == Some(name.as_bytes())),
            Err(GitError::Failed {
                code: Some(128),
                stderr,
            }) if stderr.trim_end().ends_with("is not a valid branch name") => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Create and switch to a branch, optionally starting at another commit.
    pub fn create_branch(&self, name: &str, start: Option<&str>) -> Result<(), GitError> {
        self.require_branch_name(name)?;
        let mut args: Vec<_> = ["switch", "--no-track", "-c", name, "--"]
            .map(OsString::from)
            .into();
        if let Some(start) = start {
            let oid = self
                .resolve_commit(start)?
                .ok_or_else(|| branch_error(format!("No commit named {start:?}")))?;
            args.push(oid.into());
        }
        self.git.invoke(&args, &[], Mode::Write, None)?;
        Ok(())
    }

    /// Create and switch to a local branch tracking the selected remote ref.
    pub fn checkout_remote(&self, remote: &str, branch: &str) -> Result<(), GitError> {
        self.require_branch_name(branch)?;
        if !self.remotes()?.iter().any(|name| name == remote) {
            return Err(branch_error(format!("No remote named {remote:?}")));
        }
        let reference = format!("refs/remotes/{remote}/{branch}");
        let args = ["switch", "-c", branch, "--track", "--", &reference].map(OsString::from);
        self.git.invoke(&args, &[], Mode::Write, None)?;
        Ok(())
    }

    /// Delete a local branch. Git checks merge status and linked worktrees.
    pub fn delete_branch(&self, name: &str, force: bool) -> Result<DeleteOutcome, GitError> {
        self.require_branch_name(name)?;
        if self
            .branches()?
            .iter()
            .any(|branch| branch.current && branch.name == name)
        {
            return Err(branch_error(format!(
                "Cannot delete the current branch {name:?}"
            )));
        }
        let args = ["branch", if force { "-D" } else { "-d" }, "--", name].map(OsString::from);
        match self.git.invoke(&args, &[], Mode::Write, None) {
            Ok(_) => Ok(DeleteOutcome::Deleted),
            Err(GitError::Failed {
                code: Some(1),
                stderr,
            }) if !force
                && stderr.lines().any(|line| {
                    line.starts_with("error: ") && line.ends_with(" is not fully merged")
                }) =>
            {
                Ok(DeleteOutcome::NotMerged)
            }
            Err(error) => Err(error),
        }
    }

    fn require_branch_name(&self, name: &str) -> Result<(), GitError> {
        if self.check_branch_name(name)? {
            Ok(())
        } else {
            Err(branch_error(format!("Invalid branch name {name:?}")))
        }
    }

    /// Switch to an existing local branch, preserving Git's dirty-worktree checks.
    pub fn switch(&self, name: &str) -> Result<(), GitError> {
        self.switch_with_timeout(name, None)
    }

    fn switch_with_timeout(&self, name: &str, timeout: Option<Duration>) -> Result<(), GitError> {
        if name.starts_with('-') || !self.branches()?.iter().any(|branch| branch.name == name) {
            return Err(GitError::Failed {
                code: None,
                stderr: format!("No local branch named {name:?}"),
            });
        }
        let args = ["switch", "--no-guess", "--", name].map(OsString::from);
        self.git.invoke(&args, &[], Mode::Write, timeout)?;
        Ok(())
    }
}

fn branch_error(stderr: String) -> GitError {
    GitError::Failed { code: None, stderr }
}

fn parse_branch(line: &str) -> Result<Branch, GitError> {
    let fields: Vec<_> = line.split('\0').collect();
    match fields.as_slice() {
        [name, oid, head @ ("*" | " ")]
            if !name.is_empty()
                && matches!(oid.len(), 40 | 64)
                && oid.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Ok(Branch {
                name: (*name).to_owned(),
                oid: (*oid).to_owned(),
                current: *head == "*",
            })
        }
        _ => Err(GitError::Parse("invalid local branch record".into())),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn switch_timeout_cleans_up_the_index_lock_after_a_slow_smudge() {
        let fixture = Fixture::new();
        fs::write(fixture.root.join(".gitattributes"), "f filter=slow\n").unwrap();
        fs::write(fixture.root.join("f"), "main\n").unwrap();
        fixture.commit_all("main");
        fixture.git(&["switch", "-c", "other"]);
        fs::write(fixture.root.join("f"), "other\n").unwrap();
        fixture.commit_all("other");
        fixture.git(&["switch", "main"]);
        fixture.git(&[
            "config",
            "filter.slow.smudge",
            "if test -f .git/index.lock; then printf locked > .git/smudge-started; fi; /bin/sleep 10; /bin/cat",
        ]);

        let repo = fixture.open(&fixture.root);
        let result = repo.switch_with_timeout("other", Some(Duration::from_secs(1)));
        assert!(matches!(result, Err(GitError::TimedOut)), "{result:?}");
        assert_eq!(
            fs::read(fixture.root.join(".git/smudge-started")).unwrap(),
            b"locked"
        );
        assert!(!fixture.root.join(".git/index.lock").exists());

        fs::write(fixture.root.join("recovery"), "after timeout\n").unwrap();
        repo.stage(&[Path::new("recovery")]).unwrap();
        assert_eq!(fixture.git(&["show", ":recovery"]), b"after timeout\n");
    }
}
