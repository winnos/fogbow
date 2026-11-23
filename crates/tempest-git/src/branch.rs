use std::{ffi::OsString, time::Duration};

use crate::{GitError, Repository, invoke::Mode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub oid: String,
    pub current: bool,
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
