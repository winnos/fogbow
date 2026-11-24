use std::{ffi::OsString, path::PathBuf};

use crate::{Entry, GitError, Repository, invoke::Mode, log::valid_oid};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub oid: String,
    pub index: usize,
    pub message: String,
    pub branch: Option<String>,
    pub time: i64,
    pub base: String,
    pub has_untracked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Clean,
    Conflicted(Vec<PathBuf>),
}

impl Repository {
    /// The stash stack is shared across the repository's worktrees.
    pub fn stash_list(&self) -> Result<Vec<Stash>, GitError> {
        let args = [
            "stash",
            "list",
            "--no-color",
            "--no-show-signature",
            "-z",
            "--format=%H%x00%gd%x00%gs%x00%ct%x00%P",
        ]
        .map(OsString::from);
        let output = self.git.invoke(&args, &[], Mode::Read, None)?;
        if output.is_empty() {
            return Ok(Vec::new());
        }
        let records = output
            .strip_suffix(b"\0")
            .ok_or_else(|| GitError::Parse("unterminated stash record".into()))?;
        let fields: Vec<_> = records.split(|&byte| byte == 0).collect();
        fields.chunks(5).map(parse_stash).collect()
    }

    /// Save changes across the whole worktree, including paths outside the opened project.
    pub fn stash_save(
        &self,
        message: &str,
        include_untracked: bool,
    ) -> Result<Option<Stash>, GitError> {
        let before = self.resolve_commit("refs/stash")?;
        // Stash's internal clean uses Git's root pathspec. This command
        // takes a message and no caller-supplied pathspecs.
        let mut args = ["--no-literal-pathspecs", "stash", "push"]
            .map(OsString::from)
            .to_vec();
        if include_untracked {
            args.push("--include-untracked".into());
        }
        args.extend(["-m".into(), message.into()]);
        self.git.invoke(&args, &[], Mode::Write, None)?;
        let after = self.resolve_commit("refs/stash")?;
        if before == after {
            return Ok(None);
        }
        let Some(oid) = after else {
            return Ok(None);
        };
        Ok(self
            .stash_list()?
            .into_iter()
            .find(|entry| entry.oid == oid))
    }

    /// Apply an entry by object ID and leave it on the stack.
    pub fn stash_apply(&self, oid: &str) -> Result<ApplyOutcome, GitError> {
        let entry = if valid_oid(oid) {
            self.stash_list()?
                .into_iter()
                .find(|entry| entry.oid.eq_ignore_ascii_case(oid))
        } else {
            None
        };
        let entry = entry.ok_or_else(|| GitError::Failed {
            code: None,
            stderr: format!("No stash with commit ID {oid:?}"),
        })?;
        let args = ["stash", "apply", &entry.oid].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Write, None)?;
        if output.code == Some(0) {
            return Ok(ApplyOutcome::Clean);
        }
        let conflicts: Vec<_> = self
            .status_for(None)?
            .entries
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Conflicted { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        if conflicts.is_empty() {
            Err(GitError::Failed {
                code: output.code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
        } else {
            Ok(ApplyOutcome::Conflicted(conflicts))
        }
    }
}

fn parse_stash(fields: &[&[u8]]) -> Result<Stash, GitError> {
    let [oid, selector, subject, time, parents] = fields else {
        return Err(GitError::Parse("incomplete stash record".into()));
    };
    let oid = String::from_utf8_lossy(oid);
    let index = String::from_utf8_lossy(selector)
        .strip_prefix("stash@{")
        .and_then(|rest| rest.strip_suffix('}'))
        .and_then(|index| index.parse().ok())
        .ok_or_else(|| GitError::Parse("invalid stash selector".into()))?;
    let time = String::from_utf8_lossy(time)
        .parse()
        .map_err(|_| GitError::Parse("invalid stash time".into()))?;
    let parents = String::from_utf8_lossy(parents);
    let parents: Vec<_> = parents.split_ascii_whitespace().collect();
    if !valid_oid(&oid)
        || !(2..=3).contains(&parents.len())
        || parents.iter().any(|parent| !valid_oid(parent))
    {
        return Err(GitError::Parse("invalid stash commit or parents".into()));
    }
    let subject = String::from_utf8_lossy(subject);
    let (branch, message) = subject
        .strip_prefix("On ")
        .or_else(|| subject.strip_prefix("WIP on "))
        .and_then(|rest| rest.split_once(": "))
        .map_or((None, subject.as_ref()), |(branch, message)| {
            (
                (branch != "(no branch)").then(|| branch.to_owned()),
                message,
            )
        });
    Ok(Stash {
        oid: oid.into_owned(),
        index,
        message: message.to_owned(),
        branch,
        time,
        base: parents[0].to_owned(),
        has_untracked: parents.len() == 3,
    })
}
