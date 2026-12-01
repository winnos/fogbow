use std::{ffi::OsString, fs, io, path::PathBuf, time::Duration};

use tempest_process::ProcessError;

use crate::{
    Cancel, CommitSummary, GitError, PathChange, Repository,
    history::parse_name_status,
    invoke::Mode,
    log::{LOG_FLAGS, LOG_FORMAT, parse_summary, valid_oid},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: PathBuf,
    pub previous_path: Option<PathBuf>,
    pub change: PathChange,
    /// Full commit ID for the earlier side, when there is one.
    pub left: Option<String>,
    /// Full commit ID for the later side.
    pub right: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    pub summary: CommitSummary,
    pub body: String,
    pub committer_name: String,
    pub committer_time: i64,
    pub files: Vec<ChangedFile>,
}

impl Repository {
    /// Read a commit's message and changed files relative to its first parent.
    pub fn commit_details(&self, oid: &str, cancel: &Cancel) -> Result<CommitDetails, GitError> {
        if !valid_oid(oid) {
            return Err(commit_id_error());
        }
        let mut args = ["-c", "log.follow=false", "show"]
            .map(OsString::from)
            .to_vec();
        args.extend(LOG_FLAGS.iter().map(OsString::from));
        args.extend([
            "--no-notes".into(),
            "--root".into(),
            "--name-status".into(),
            "-z".into(),
            "-M".into(),
            "--diff-merges=first-parent".into(),
            format!("--format={LOG_FORMAT}%x00%b%x00%cn%x00%ct").into(),
            format!("{oid}^{{commit}}").into(),
            "--".into(),
        ]);
        let output = self.git.invoke_read(&args, &[], None, cancel)?;
        let mut fields = output.splitn(11, |&byte| byte == 0);
        let summary = parse_summary(&fields.by_ref().take(7).collect::<Vec<_>>())?;
        if !summary.oid.eq_ignore_ascii_case(oid) {
            return Err(commit_id_error());
        }
        let missing_metadata = || GitError::Parse("incomplete commit details record".into());
        let body =
            String::from_utf8_lossy(fields.next().ok_or_else(missing_metadata)?).into_owned();
        let committer_name =
            String::from_utf8_lossy(fields.next().ok_or_else(missing_metadata)?).into_owned();
        let committer_time = String::from_utf8_lossy(fields.next().ok_or_else(missing_metadata)?)
            .parse()
            .map_err(|_| GitError::Parse("invalid committer time".into()))?;
        let records = fields.next().ok_or_else(missing_metadata)?;
        let files = parse_changed_files(
            records,
            summary.parents.first().map(String::as_str),
            &summary.oid,
        )?;
        Ok(CommitDetails {
            summary,
            body,
            committer_name,
            committer_time,
            files,
        })
    }

    /// Commit the staged changes with the supplied message.
    pub fn commit(&self, message: &str) -> Result<(), GitError> {
        self.commit_with_timeout(message, false, None, None)
    }

    /// Amend HEAD with the staged changes and the supplied message.
    pub fn commit_amend(&self, message: &str) -> Result<(), GitError> {
        self.commit_with_timeout(message, true, None, None)
    }

    /// Commit or amend with cancellation that waits for the Git child to be reaped.
    pub fn commit_cancellable(
        &self,
        message: &str,
        amend: bool,
        cancel: &Cancel,
    ) -> Result<(), GitError> {
        self.commit_with_timeout(message, amend, None, Some(cancel))
    }

    fn commit_with_timeout(
        &self,
        message: &str,
        amend: bool,
        timeout: Option<Duration>,
        cancel: Option<&Cancel>,
    ) -> Result<(), GitError> {
        let mut args = vec!["commit".into(), "--quiet".into()];
        if amend {
            args.push("--amend".into());
        }
        args.extend(["--cleanup=verbatim", "-F", "-"].map(OsString::from));
        self.git
            .invoke_write(&args, message.as_bytes(), timeout, cancel)?;
        Ok(())
    }

    /// Read HEAD's full commit message. An unborn HEAD has no message.
    pub fn head_message(&self) -> Result<Option<String>, GitError> {
        let head = self.git.invoke_raw(
            &["rev-parse", "--verify", "--quiet", "HEAD"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let oid = match head.code {
            Some(0) => String::from_utf8_lossy(&head.stdout),
            Some(1) => return Ok(None),
            code => {
                return Err(GitError::Failed {
                    code,
                    stderr: String::from_utf8_lossy(&head.stderr).into_owned(),
                });
            }
        };
        let message = self.git.invoke(
            &[
                "log",
                "-1",
                "--no-show-signature",
                "--no-notes",
                "--no-decorate",
                "--encoding=UTF-8",
                "--format=format:%B",
                oid.trim_end(),
                "--",
            ]
            .map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        Ok(Some(String::from_utf8_lossy(&message).into_owned()))
    }

    /// Read Git's per-worktree MERGE_MSG, if present.
    pub fn merge_message(&self) -> Result<Option<String>, GitError> {
        match fs::read(self.git_dir()?.join("MERGE_MSG")) {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(GitError::Process(ProcessError::Io(error))),
        }
    }
}

pub(crate) fn commit_id_error() -> GitError {
    GitError::Failed {
        code: None,
        stderr: "Expected a full commit ID".into(),
    }
}

pub(crate) fn parse_changed_files(
    output: &[u8],
    left: Option<&str>,
    right: &str,
) -> Result<Vec<ChangedFile>, GitError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let records = output
        .strip_suffix(b"\0")
        .ok_or_else(|| GitError::Parse("unterminated changed path record".into()))?;
    let mut fields = records.split(|&byte| byte == 0);
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        if let Some((change, path, previous_path)) = parse_name_status(status, &mut fields)? {
            files.push(ChangedFile {
                path,
                previous_path,
                change,
                left: left.map(str::to_owned),
                right: right.to_owned(),
            });
        }
    }
    Ok(files)
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, io, path::Path, thread, time::Instant};

    use super::*;
    use crate::test_support::Fixture;

    struct ChildPid(Option<libc::pid_t>);

    impl Drop for ChildPid {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: the fixture recorded the direct PID of its own sleep process.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }

    impl ChildPid {
        fn wait_until_gone(&mut self) -> bool {
            let pid = self.0.unwrap();
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(2) {
                // SAFETY: signal zero checks this positive PID without sending a signal.
                if unsafe { libc::kill(pid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                {
                    self.0 = None;
                    return true;
                }
                thread::sleep(Duration::from_millis(10));
            }
            false
        }
    }

    fn assert_no_locks(directory: &Path) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            assert_ne!(
                path.extension().and_then(|value| value.to_str()),
                Some("lock"),
                "{path:?}"
            );
            if entry.file_type().unwrap().is_dir() {
                assert_no_locks(&path);
            }
        }
    }

    #[test]
    fn hook_timeout_kills_its_descendant_and_leaves_no_locks_or_commit() {
        let _guard = crate::lock_hook_fixture();
        let fixture = Fixture::new();
        fs::write(fixture.root.join("f"), "before\n").unwrap();
        fixture.commit_all("base");
        let head = fixture.git(&["rev-parse", "HEAD"]);
        fs::write(fixture.root.join("f"), "staged\n").unwrap();
        let repo = fixture.open(&fixture.root);
        repo.stage(&[Path::new("f")]).unwrap();
        fixture.hook(
            "pre-commit",
            "/bin/sleep 60 &\nprintf '%s\\n' \"$!\" > .git/hook-child.pid\nwait",
        );

        let result =
            repo.commit_with_timeout("slow hook", false, Some(Duration::from_secs(1)), None);
        let pid: libc::pid_t = fs::read_to_string(fixture.root.join(".git/hook-child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(pid > 1);
        let mut child = ChildPid(Some(pid));
        assert!(matches!(result, Err(GitError::TimedOut)), "{result:?}");
        assert!(child.wait_until_gone(), "hook descendant survived");
        assert_no_locks(&fixture.root.join(".git"));
        assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
    }
}
