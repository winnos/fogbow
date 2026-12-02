use std::{ffi::OsString, io::ErrorKind, path::PathBuf};

use tempest_process::ProcessError;

use crate::{
    Cancel, ChangedFile, Entry, GitError, PathChange, Repository, commit::parse_changed_files,
    invoke::Mode, log::valid_oid, path_from_bytes,
};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StashSaveOptions {
    pub include_untracked: bool,
    pub keep_index: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Clean,
    Conflicted(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopOutcome {
    pub apply: ApplyOutcome,
    pub dropped: bool,
    pub drop_error: Option<StashDropError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StashDropError {
    Stale {
        restored: bool,
        dropped: Option<String>,
    },
    Other(String),
}

struct StashRecord {
    stash: Stash,
    subject: String,
    untracked: Option<String>,
}

impl Repository {
    /// The stash stack is shared across the repository's worktrees.
    pub fn stash_list(&self) -> Result<Vec<Stash>, GitError> {
        self.stash_list_cancellable(&Cancel::default())
    }

    pub fn stash_list_cancellable(&self, cancel: &Cancel) -> Result<Vec<Stash>, GitError> {
        Ok(self
            .stash_records_cancellable(cancel)?
            .into_iter()
            .map(|record| record.stash)
            .collect())
    }

    #[cfg(test)]
    fn stash_records(&self) -> Result<Vec<StashRecord>, GitError> {
        self.stash_records_cancellable(&Cancel::default())
    }

    fn stash_records_cancellable(&self, cancel: &Cancel) -> Result<Vec<StashRecord>, GitError> {
        let args = [
            "stash",
            "list",
            "--no-color",
            "--no-show-signature",
            "-z",
            "--format=%H%x00%gd%x00%gs%x00%ct%x00%P",
        ]
        .map(OsString::from);
        let output = self.git.invoke_read(&args, &[], None, cancel)?;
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
        self.stash_push(
            message,
            StashSaveOptions {
                include_untracked,
                ..StashSaveOptions::default()
            },
        )
    }

    /// Save worktree changes, optionally retaining staged changes and including untracked files.
    pub fn stash_push(
        &self,
        message: &str,
        options: StashSaveOptions,
    ) -> Result<Option<Stash>, GitError> {
        self.stash_push_with_cancel(message, options, None)
    }

    pub fn stash_push_cancellable(
        &self,
        message: &str,
        options: StashSaveOptions,
        cancel: &Cancel,
    ) -> Result<Option<Stash>, GitError> {
        self.stash_push_with_cancel(message, options, Some(cancel))
    }

    fn stash_push_with_cancel(
        &self,
        message: &str,
        options: StashSaveOptions,
        cancel: Option<&Cancel>,
    ) -> Result<Option<Stash>, GitError> {
        let before = self.resolve_commit_with_cancel("refs/stash", cancel)?;
        // Stash's internal clean uses Git's root pathspec. This command
        // takes a message and no caller-supplied pathspecs.
        let mut args = ["--no-literal-pathspecs", "stash", "push"]
            .map(OsString::from)
            .to_vec();
        if options.include_untracked {
            args.push("--include-untracked".into());
        }
        if options.keep_index {
            args.push("--keep-index".into());
        }
        args.extend(["-m".into(), message.into()]);
        self.git.invoke_write(&args, &[], None, cancel)?;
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

    /// List tracked changes against the stash's base and additions from its untracked parent.
    pub fn stash_changes(&self, oid: &str, cancel: &Cancel) -> Result<Vec<ChangedFile>, GitError> {
        let entry = if valid_oid(oid) {
            self.stash_records_cancellable(cancel)?
                .into_iter()
                .find(|record| record.stash.oid.eq_ignore_ascii_case(oid))
        } else {
            None
        };
        let entry = entry.ok_or_else(|| no_stash(oid))?;
        let stash = entry.stash;
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "-M",
            "--name-status",
            "--no-commit-id",
            "--no-relative",
            "--no-ext-diff",
            "--no-textconv",
            &stash.base,
            &stash.oid,
            "--",
        ]
        .map(OsString::from);
        let output = self.git.invoke_read(&args, &[], None, cancel)?;
        let mut changes = parse_changed_files(&output, Some(&stash.base), &stash.oid)?;
        if let Some(parent) = entry.untracked {
            let args = [
                "ls-tree",
                "--full-tree",
                "-r",
                "-z",
                "--name-only",
                &parent,
                "--",
            ]
            .map(OsString::from);
            let output = self.git.invoke_read(&args, &[], None, cancel)?;
            if !output.is_empty() {
                let records = output
                    .strip_suffix(b"\0")
                    .ok_or_else(|| GitError::Parse("unterminated untracked stash path".into()))?;
                for path in records.split(|&byte| byte == 0) {
                    changes.push(ChangedFile {
                        path: path_from_bytes(path.to_vec())
                            .map_err(|error| GitError::Parse(error.to_string()))?,
                        previous_path: None,
                        change: PathChange::Added,
                        left: None,
                        right: parent.clone(),
                    });
                }
            }
        }
        Ok(changes)
    }

    /// Apply an entry by object ID and leave it on the stack.
    pub fn stash_apply(&self, oid: &str) -> Result<ApplyOutcome, GitError> {
        self.stash_apply_cancellable(oid, &Cancel::default())
    }

    pub fn stash_apply_cancellable(
        &self,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<ApplyOutcome, GitError> {
        let entry = if valid_oid(oid) {
            self.stash_list_cancellable(cancel)?
                .into_iter()
                .find(|entry| entry.oid.eq_ignore_ascii_case(oid))
        } else {
            None
        };
        let entry = entry.ok_or_else(|| no_stash(oid))?;
        let args = ["stash", "apply", &entry.oid].map(OsString::from);
        let output =
            self.git
                .invoke_raw_with_env(&args, &[], Mode::Write, None, &[], Some(cancel))?;
        if output.code == Some(0) {
            return Ok(ApplyOutcome::Clean);
        }
        let conflicts: Vec<_> = self
            .status_for_cancellable(None, cancel)?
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

    /// Drop the entry at its current stack position and verify the removed ID.
    pub fn stash_drop(&self, oid: &str) -> Result<(), GitError> {
        self.stash_drop_cancellable(oid, &Cancel::default())
    }

    pub fn stash_drop_cancellable(&self, oid: &str, cancel: &Cancel) -> Result<(), GitError> {
        self.stash_drop_inner(oid, cancel, true)
    }

    fn stash_drop_inner(
        &self,
        oid: &str,
        cancel: &Cancel,
        interrupt_drop: bool,
    ) -> Result<(), GitError> {
        if !valid_oid(oid) {
            return Err(stale_stash());
        }
        let records = self.stash_records_cancellable(cancel)?;
        let entry = records
            .iter()
            .map(|record| &record.stash)
            .find(|entry| entry.oid.eq_ignore_ascii_case(oid))
            .ok_or_else(stale_stash)?;
        if !interrupt_drop && cancel.is_cancelled() {
            return Err(GitError::Process(ProcessError::Io(
                ErrorKind::Interrupted.into(),
            )));
        }
        self.drop_at(
            entry.index,
            &entry.oid,
            &records,
            interrupt_drop.then_some(cancel),
        )
    }

    pub fn stash_pop(&self, oid: &str) -> Result<PopOutcome, GitError> {
        self.stash_pop_cancellable(oid, &Cancel::default())
    }

    pub fn stash_pop_cancellable(
        &self,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<PopOutcome, GitError> {
        // Once the numeric drop starts, Pop needs its output to verify the
        // removed OID and finish any recovery even if cancellation is requested.
        self.stash_pop_with(oid, cancel, || self.stash_drop_inner(oid, cancel, false))
    }

    fn stash_pop_with(
        &self,
        oid: &str,
        cancel: &Cancel,
        drop: impl FnOnce() -> Result<(), GitError>,
    ) -> Result<PopOutcome, GitError> {
        let apply = self.stash_apply_cancellable(oid, cancel)?;
        let drop_result = (apply == ApplyOutcome::Clean).then(drop);
        let dropped = matches!(drop_result, Some(Ok(())));
        let drop_error = drop_result.and_then(Result::err).map(|error| match error {
            GitError::StaleStash { restored, dropped } => {
                StashDropError::Stale { restored, dropped }
            }
            other => StashDropError::Other(other.to_string()),
        });
        Ok(PopOutcome {
            apply,
            dropped,
            drop_error,
        })
    }

    fn drop_at(
        &self,
        index: usize,
        expected: &str,
        records: &[StashRecord],
        cancel: Option<&Cancel>,
    ) -> Result<(), GitError> {
        let selector = format!("stash@{{{index}}}");
        let args = ["stash", "drop", &selector].map(OsString::from);
        let output = self
            .git
            .invoke_raw_with_env(&args, &[], Mode::Write, None, &[], cancel)?;
        if output.code != Some(0) {
            if self
                .stash_list()?
                .get(index)
                .is_none_or(|stash| stash.oid != expected)
            {
                return Err(stale_stash());
            }
            return Err(GitError::Failed {
                code: output.code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let prefix = format!("Dropped {selector} (");
        let oid = text
            .trim_end()
            .strip_prefix(&prefix)
            .and_then(|text| text.strip_suffix(')'))
            .filter(|oid| valid_oid(oid))
            .ok_or_else(|| GitError::Parse("invalid dropped stash record".into()))?;
        if oid == expected {
            return Ok(());
        }
        let subject = self.dropped_stash_subject(oid, records);
        let args = ["stash", "store", "-m", &subject, oid].map(OsString::from);
        let restored = self.git.invoke(&args, &[], Mode::Write, None).is_ok();
        Err(GitError::StaleStash {
            restored,
            dropped: Some(oid.to_owned()),
        })
    }

    fn dropped_stash_subject(&self, oid: &str, records: &[StashRecord]) -> String {
        if let Some(record) = records.iter().find(|record| record.stash.oid == oid) {
            return record.subject.clone();
        }
        let args = [
            "show",
            "--no-show-signature",
            "--no-patch",
            "--format=%s",
            oid,
            "--",
        ]
        .map(OsString::from);
        self.git
            .invoke(&args, &[], Mode::Read, None)
            .map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .trim_end_matches('\n')
                    .to_owned()
            })
            .unwrap_or_else(|_| format!("Recovered stash {oid}"))
    }
}

fn stale_stash() -> GitError {
    GitError::StaleStash {
        restored: false,
        dropped: None,
    }
}

fn no_stash(oid: &str) -> GitError {
    GitError::Failed {
        code: None,
        stderr: format!("No stash with commit ID {oid:?}"),
    }
}

fn parse_stash(fields: &[&[u8]]) -> Result<StashRecord, GitError> {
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
    let stash = Stash {
        oid: oid.into_owned(),
        index,
        message: message.to_owned(),
        branch,
        time,
        base: parents[0].to_owned(),
        has_untracked: parents.len() == 3,
    };
    Ok(StashRecord {
        stash,
        subject: subject.into_owned(),
        untracked: parents.get(2).map(|parent| (*parent).to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::{Fixture, SleepingHook};

    fn stack() -> (Fixture, Repository, Stash, Stash) {
        let fixture = Fixture::new();
        let file = fixture.root.join("file");
        fs::write(&file, "base\n").unwrap();
        fixture.commit_all("base");
        let repo = fixture.open(&fixture.root);
        fs::write(&file, "first\n").unwrap();
        let expected = repo.stash_save("expected", false).unwrap().unwrap();
        fs::write(&file, "second\n").unwrap();
        let other = repo.stash_save("other", false).unwrap().unwrap();
        (fixture, repo, expected, other)
    }

    #[test]
    fn stash_drop_at_restores_the_entry_at_a_stale_index_with_its_subject() {
        let _guard = crate::lock_hook_fixture();
        let (_fixture, repo, expected, other) = stack();
        let records = repo.stash_records().unwrap();
        let result = repo.drop_at(0, &expected.oid, &records, None);
        assert!(
            matches!(result, Err(GitError::StaleStash { restored: true, dropped: Some(oid) }) if oid == other.oid)
        );
        assert_eq!(
            repo.stash_list().unwrap(),
            [
                other,
                Stash {
                    index: 1,
                    ..expected
                }
            ]
        );
    }

    #[test]
    fn cancelling_pop_during_a_stale_drop_preserves_the_other_stash() {
        let _guard = crate::lock_hook_fixture();
        let (fixture, mut repo, expected, other) = stack();
        repo.stash_drop(&other.oid).unwrap();
        // Replace the stack after Pop resolves the selector. Disable hooks
        // for the external commands so the hold belongs to Pop's drop.
        repo.git.program = fixture.script(
            "replace-stash",
            &format!(
                "case \" $* \" in\n\
                 *' stash drop stash@{{0}} ')\n\
                 git -c core.hooksPath=/dev/null stash drop 'stash@{{0}}' >/dev/null &&\n\
                 git -c core.hooksPath=/dev/null stash store -m 'On main: other' {} || exit 1;;\n\
                 esac\nexec git \"$@\"",
                other.oid
            ),
        );
        let holder = SleepingHook::watch_pid(fixture.root.join(".git/hooks/drop.pid"));
        fixture.hook(
            "reference-transaction",
            "[ \"$1\" = committed ] && [ ! -e .git/hooks/drop.pid ] || exit 0\n\
             read -r old new ref && [ \"$ref\" = refs/stash ] || exit 0\n\
             printf '%s\\n' \"$$\" > .git/hooks/drop.pid\n\
             exec /bin/sleep 1",
        );
        let cancel = Cancel::new();
        let result = holder.cancel_while_running(&cancel, || {
            repo.stash_pop_cancellable(&expected.oid, &cancel)
        });
        assert_eq!(fs::read(fixture.root.join("file")).unwrap(), b"first\n");
        assert_eq!(
            repo.stash_list().unwrap().as_slice(),
            std::slice::from_ref(&other),
            "interrupted drop lost the replacement stash: {result:?}"
        );
        assert_eq!(
            result.unwrap(),
            PopOutcome {
                apply: ApplyOutcome::Clean,
                dropped: false,
                drop_error: Some(StashDropError::Stale {
                    restored: true,
                    dropped: Some(other.oid),
                }),
            }
        );
    }

    #[test]
    fn stash_pop_reports_a_clean_apply_when_the_drop_races() {
        let _guard = crate::lock_hook_fixture();
        let (fixture, repo, expected, other) = stack();
        let records = repo.stash_records().unwrap();
        let result = repo
            .stash_pop_with(&expected.oid, &Cancel::default(), || {
                repo.drop_at(0, &expected.oid, &records, None)
            })
            .unwrap();
        assert_eq!(
            result,
            PopOutcome {
                apply: ApplyOutcome::Clean,
                dropped: false,
                drop_error: Some(StashDropError::Stale {
                    restored: true,
                    dropped: Some(other.oid.clone())
                }),
            }
        );
        assert_eq!(fs::read(fixture.root.join("file")).unwrap(), b"first\n");
        assert_eq!(
            repo.stash_list().unwrap(),
            [
                other,
                Stash {
                    index: 1,
                    ..expected
                }
            ]
        );
    }

    #[test]
    fn stash_failed_restore_reports_the_commit_id_and_attempts_restore_once() {
        let _guard = crate::lock_hook_fixture();
        let (fixture, repo, expected, other) = stack();
        fixture.hook("reference-transaction", &format!(
            "if test \"$1\" = prepared; then\nwhile read -r old new ref; do\n  if test \"$ref\" = refs/stash && test \"$new\" = {}; then\n    printf attempted >> .git/restore-attempts\n    exit 1\n  fi\ndone\nfi\n",
            expected.oid
        ));
        let records = repo.stash_records().unwrap();
        let result = repo.drop_at(1, &other.oid, &records, None);
        assert!(
            matches!(result, Err(GitError::StaleStash { restored: false, dropped: Some(oid) }) if oid == expected.oid)
        );
        assert_eq!(
            fs::read(fixture.root.join(".git/restore-attempts")).unwrap(),
            b"attempted"
        );
        assert_eq!(repo.stash_list().unwrap(), [other]);
    }
}
