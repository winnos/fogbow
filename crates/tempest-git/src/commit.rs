use std::{ffi::OsString, fs, io, time::Duration};

use tempest_process::ProcessError;

use crate::{Cancel, GitError, Repository, invoke::Mode};

impl Repository {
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
