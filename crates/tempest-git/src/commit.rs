use std::{ffi::OsString, time::Duration};

use crate::{GitError, Repository, invoke::Mode};

impl Repository {
    /// Commit the staged changes with the supplied message and return the new HEAD ID.
    pub fn commit(&self, message: &str) -> Result<String, GitError> {
        self.commit_with_timeout(message, None)
    }

    fn commit_with_timeout(
        &self,
        message: &str,
        timeout: Option<Duration>,
    ) -> Result<String, GitError> {
        self.git.invoke(
            &["commit", "--cleanup=verbatim", "-F", "-"].map(OsString::from),
            message.as_bytes(),
            Mode::Write,
            timeout,
        )?;
        let output = self.git.invoke(
            &["rev-parse", "--verify", "HEAD"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let oid = output.strip_suffix(b"\n").unwrap_or(&output);
        if !matches!(oid.len(), 40 | 64) || !oid.iter().all(u8::is_ascii_hexdigit) {
            return Err(GitError::Parse("invalid commit ID".into()));
        }
        Ok(String::from_utf8_lossy(oid).into_owned())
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

        let result = repo.commit_with_timeout("slow hook", Some(Duration::from_secs(1)));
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
