use std::{
    collections::{HashSet, VecDeque},
    ffi::OsString,
    fmt, io,
};

use tempest_process::{Collected, Event, ExitStatus, ProcessError, Stream};

use crate::{
    Cancel, GitError, Progress, Repository,
    invoke::Mode,
    progress::{Lines, parse, redact},
};

const STDOUT_BYTES: usize = 1024 * 1024;
const STDERR_BYTES: usize = 64 * 1024;
const AUTH_MARKERS: &[&str] = &[
    "terminal prompts disabled",
    "could not read Username",
    "could not read Password",
    "Authentication failed",
    "Permission denied (publickey",
    "Host key verification failed",
    "returned error: 401",
    "returned error: 403",
];

#[derive(Debug)]
pub enum SyncError {
    Cancelled,
    AuthRequired { remote: String },
    NoUpstream,
    DetachedHead,
    UnknownRemote(String),
    Git(GitError),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Git sync was cancelled"),
            Self::AuthRequired { remote } => write!(f, "Authentication required for {remote:?}"),
            Self::NoUpstream => f.write_str("The current branch has no remote upstream"),
            Self::DetachedHead => f.write_str("HEAD is detached"),
            Self::UnknownRemote(remote) => write!(f, "Unknown Git remote {remote:?}"),
            Self::Git(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SyncError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            _ => None,
        }
    }
}

impl From<GitError> for SyncError {
    fn from(error: GitError) -> Self {
        Self::Git(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub remote: String,
    pub branch: String,
    pub tracking_ref: String,
}

#[derive(Debug)]
pub struct RemoteFetch {
    pub remote: String,
    pub error: Option<SyncError>,
}

impl Repository {
    /// List configured remote names in Git's order.
    pub fn remotes(&self) -> Result<Vec<String>, GitError> {
        let output = self
            .git
            .invoke_raw(&["remote".into()], &[], Mode::Read, None)?;
        Ok(read_result(output)?.lines().map(str::to_owned).collect())
    }

    /// Return the current branch's tracked remote branch, if configured.
    pub fn upstream(&self) -> Result<Option<Upstream>, SyncError> {
        let reference = format!("refs/heads/{}", self.current_branch()?);
        let args = [
            "for-each-ref",
            "--format=%(refname)%00%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
            &reference,
        ]
        .map(OsString::from);
        let text = read_result(self.git.invoke_raw(&args, &[], Mode::Read, None)?)?;
        let prefix = format!("{reference}\0");
        let Some(record) = text.lines().find_map(|line| line.strip_prefix(&prefix)) else {
            return Ok(None);
        };
        let Some((remote, refs)) = record.split_once('\0') else {
            return Err(GitError::Parse("invalid upstream record".into()).into());
        };
        let Some((remote_ref, tracking_ref)) = refs.split_once('\0') else {
            return Err(GitError::Parse("invalid upstream record".into()).into());
        };
        if matches!(remote, "" | ".") || tracking_ref.is_empty() {
            return Ok(None);
        }
        let Some(branch) = remote_ref.strip_prefix("refs/heads/") else {
            return Ok(None);
        };
        Ok(Some(Upstream {
            remote: remote.into(),
            branch: branch.into(),
            tracking_ref: tracking_ref.into(),
        }))
    }

    pub(crate) fn current_branch(&self) -> Result<String, SyncError> {
        let args = ["symbolic-ref", "--quiet", "HEAD"].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        if output.code == Some(1) {
            return Err(SyncError::DetachedHead);
        }
        read_result(output)?
            .trim_end_matches('\n')
            .strip_prefix("refs/heads/")
            .filter(|branch| !branch.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| GitError::Parse("invalid symbolic HEAD".into()).into())
    }

    pub(crate) fn checked_remote(&self, name: &str) -> Result<(), SyncError> {
        if name.starts_with('-')
            || name.contains(':')
            || !self.remotes()?.iter().any(|remote| remote == name)
        {
            return Err(SyncError::UnknownRemote(redact(name)));
        }
        Ok(())
    }

    /// Fetch the configured remote, streaming progress until Git exits.
    pub fn fetch(
        &self,
        remote: &str,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<(), SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        self.checked_remote(remote)?;
        let args = ["fetch", "--progress", "--no-auto-maintenance", remote].map(OsString::from);
        let output = self.run_streamed(remote, &args, progress, cancel)?;
        if output.code == Some(0) {
            Ok(())
        } else {
            Err(failure(remote, &output))
        }
    }

    /// Fetch eligible remotes in Git's order and collect their individual results.
    pub fn fetch_all(
        &self,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<Vec<RemoteFetch>, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let remotes = self.remotes()?;
        let skipped = self.fetch_all_exclusions()?;
        let mut fetched = Vec::new();
        for remote in remotes.into_iter().filter(|name| !skipped.contains(name)) {
            let error = self.fetch(&remote, progress, cancel).err();
            if matches!(error, Some(SyncError::Cancelled)) {
                return Err(SyncError::Cancelled);
            }
            fetched.push(RemoteFetch {
                remote: redact(&remote),
                error,
            });
        }
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        Ok(fetched)
    }

    fn fetch_all_exclusions(&self) -> Result<HashSet<String>, GitError> {
        let args = [
            "config",
            "--null",
            "--type=bool",
            "--get-regexp",
            r"^remote\..*\.(skipfetchall|skipdefaultupdate)$",
        ]
        .map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        let mut skipped = HashSet::new();
        if output.code == Some(1) && output.stderr.is_empty() {
            return Ok(skipped);
        }
        let settings = read_result(output)?;
        for entry in settings.split_terminator('\0') {
            let Some((key, value)) = entry.split_once('\n') else {
                return Err(GitError::Parse("invalid fetch-all config record".into()));
            };
            let Some((remote, _)) = key
                .strip_prefix("remote.")
                .and_then(|key| key.rsplit_once('.'))
            else {
                return Err(GitError::Parse("invalid fetch-all config key".into()));
            };
            // Git applies the two setting names as aliases in config order.
            match value {
                "true" => {
                    skipped.insert(remote.to_owned());
                }
                "false" => {
                    skipped.remove(remote);
                }
                _ => return Err(GitError::Parse("invalid fetch-all config value".into())),
            }
        }
        Ok(skipped)
    }
}

fn read_result(output: Collected) -> Result<String, GitError> {
    if output.code != Some(0) {
        return Err(GitError::Failed {
            code: output.code,
            stderr: redact(&String::from_utf8_lossy(&output.stderr)),
        });
    }
    String::from_utf8(output.stdout).map_err(|error| GitError::Parse(error.to_string()))
}

pub(crate) struct Streamed {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Repository {
    pub(crate) fn run_streamed(
        &self,
        remote: &str,
        args: &[OsString],
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<Streamed, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let running = self.git.stream(args, &[])?;
        let killer = running.killer();
        let _registration = cancel.register(killer.clone());
        let mut stdout = Vec::new();
        let mut output_limit = false;
        let mut lines = Lines::default();
        let mut stderr = VecDeque::<String>::new();
        let mut stderr_bytes = 0;
        let mut unsafe_directory = false;
        let mut emit = |line: &str| {
            unsafe_directory |= line.contains("detected dubious ownership");
            stderr_bytes += line.len() + 1;
            while stderr_bytes > STDERR_BYTES {
                stderr_bytes -= stderr.pop_front().expect("one line fits in the tail").len();
            }
            stderr.push_back(format!("{line}\n"));
            if let Some(event) = parse(remote, line) {
                progress(event);
            }
        };
        let code = loop {
            match running.events().recv() {
                Ok(Event::Stdout(chunk)) if !output_limit => {
                    if stdout.len() + chunk.len() > STDOUT_BYTES {
                        output_limit = true;
                        killer.kill();
                    } else {
                        stdout.extend(chunk);
                    }
                }
                Ok(Event::Stdout(_)) => {}
                Ok(Event::Stderr(chunk)) => lines.push(&chunk, &mut emit),
                Ok(Event::Exited(ExitStatus::Code(code))) => break Some(code),
                Ok(Event::Exited(ExitStatus::Signal(_))) => break None,
                Err(error) => {
                    return Err(GitError::Process(ProcessError::Io(io::Error::other(error))).into());
                }
            }
        };
        lines.finish(&mut emit);
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        if output_limit {
            return Err(GitError::Process(ProcessError::OutputLimit(Stream::Stdout)).into());
        }
        if code != Some(0) && unsafe_directory {
            return Err(GitError::UnsafeDirectory.into());
        }
        Ok(Streamed {
            code,
            stdout,
            stderr: stderr.into_iter().collect(),
        })
    }
}

pub(crate) fn failure(remote: &str, output: &Streamed) -> SyncError {
    if AUTH_MARKERS
        .iter()
        .any(|marker| output.stderr.contains(marker))
    {
        SyncError::AuthRequired {
            remote: redact(remote),
        }
    } else {
        GitError::Failed {
            code: output.code,
            stderr: redact(&output.stderr),
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{
        lock_hook_fixture,
        test_support::{Fixture, SleepingHook},
    };

    #[test]
    fn checked_remote_refuses_options_transports_and_unconfigured_names() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        for (input, expected) in [
            ("-x", "-x"),
            ("file:///tmp/r", "file:///tmp/r"),
            ("a/b", "a/b"),
            ("unknown", "unknown"),
            ("https://u:SECRET@h/r", "https://***@h/r"),
            ("ext::helper", "ext::helper"),
        ] {
            let error = repo.checked_remote(input).unwrap_err();
            assert!(matches!(&error, SyncError::UnknownRemote(name) if name == expected));
            assert!(!format!("{error} {error:?}").contains("SECRET"));
        }
    }

    #[test]
    fn streams_progress_lines_from_stderr() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let mut progress = Vec::new();
        let args = [
            "-c",
            r"alias.emit=!printf 'remote: Counting objects: 25%% (1/4)\rremote: Counting objects: 100%% (4/4), done.\nremote: Ready\n' >&2; printf result",
            "emit",
        ].map(OsString::from);
        let output = repo
            .run_streamed(
                "origin",
                &args,
                &mut |event| progress.push(event),
                &Cancel::new(),
            )
            .unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, b"result");
        assert_eq!(
            progress,
            [
                Progress::Phase {
                    remote: "origin".into(),
                    phase: "Counting objects".into(),
                    current: 1,
                    total: Some(4),
                    done: false
                },
                Progress::Phase {
                    remote: "origin".into(),
                    phase: "Counting objects".into(),
                    current: 4,
                    total: Some(4),
                    done: true
                },
                Progress::Message {
                    remote: "origin".into(),
                    text: "remote: Ready".into()
                },
            ]
        );
    }

    #[test]
    fn cancel_kills_the_held_child() {
        let _lock = lock_hook_fixture();
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let hook = SleepingHook::install(&fixture, "pre-commit", "");
        let cancel = Cancel::new();
        let result = thread::scope(|scope| {
            let work = scope.spawn(|| {
                repo.run_streamed(
                    "origin",
                    &["commit", "--allow-empty", "-m", "x"].map(OsString::from),
                    &mut |_| {},
                    &cancel,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while !hook.has_started() && !work.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            cancel.cancel();
            work.join().unwrap()
        });
        hook.assert_gone();
        assert!(matches!(result, Err(SyncError::Cancelled)));
        assert!(!fixture.root.join(".git/index.lock").exists());
    }

    #[test]
    fn cancelled_token_spawns_nothing() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        fs::remove_file(&fixture.marker).unwrap();
        let cancel = Cancel::new();
        cancel.cancel();
        let args = ["version"].map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &cancel),
            Err(SyncError::Cancelled)
        ));
        assert!(!fixture.marker.exists());
    }

    #[test]
    fn untrusted_project_is_refused_before_spawn() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        fs::remove_file(&fixture.marker).unwrap();
        fs::remove_file(fixture.settings.join("trust.json")).unwrap();
        let args = ["version"].map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &Cancel::new()),
            Err(SyncError::Git(GitError::Untrusted))
        ));
        assert!(!fixture.marker.exists());
    }

    #[test]
    fn detects_git_ownership_rejection() {
        let fixture = Fixture::new();
        let mut repo = fixture.open(&fixture.root);
        repo.git
            .extra_env
            .push(("GIT_TEST_ASSUME_DIFFERENT_OWNER".into(), "1".into()));
        assert!(matches!(
            repo.run_streamed(
                "origin",
                &["status"].map(OsString::from),
                &mut |_| {},
                &Cancel::new()
            ),
            Err(SyncError::Git(GitError::UnsafeDirectory))
        ));
    }

    #[test]
    fn classifies_authentication_failures() {
        for marker in [
            "terminal prompts disabled",
            "could not read Username",
            "could not read Password",
            "Authentication failed",
            "Permission denied (publickey",
            "Host key verification failed",
            "returned error: 401",
            "returned error: 403",
            "does not appear to be a git repository",
            "returned error: 404",
        ] {
            let output = Streamed {
                code: Some(128),
                stdout: Vec::new(),
                stderr: format!("fatal: https://user:SECRET@host/repo: {marker}"),
            };
            let error = failure("origin", &output);
            if matches!(
                marker,
                "does not appear to be a git repository" | "returned error: 404"
            ) {
                assert!(matches!(
                    error,
                    SyncError::Git(GitError::Failed {
                        code: Some(128),
                        ..
                    })
                ));
            } else {
                assert!(matches!(&error, SyncError::AuthRequired { remote } if remote == "origin"));
            }
            assert!(!format!("{error} {error:?}").contains("SECRET"));
        }
    }

    #[test]
    fn stderr_tail_starts_with_a_complete_redacted_line() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let mut progress = Vec::new();
        let line = format!("{} 'https://user:SECRET@host/repo'", "x".repeat(1000));
        let args = [
            "-c",
            &format!("alias.emit=!i=0; while test \"$i\" -lt 70; do printf '%s\n' \"$i {line}\" >&2; i=$((i+1)); done; exit 128"),
            "emit",
        ].map(OsString::from);
        let output = repo
            .run_streamed(
                "origin",
                &args,
                &mut |event| progress.push(event),
                &Cancel::new(),
            )
            .unwrap();
        let line = redact(&line);
        let recent = (0..70)
            .rev()
            .map(|i| format!("{i} {line}\n"))
            .take(STDERR_BYTES / (line.len() + 4))
            .collect::<Vec<_>>();
        assert_eq!(output.stderr, recent.into_iter().rev().collect::<String>());
        assert_eq!(progress.len(), 70);
        assert!(!format!("{progress:?}").contains("SECRET"));
        assert!(!format!("{:?}", failure("origin", &output)).contains("SECRET"));
    }

    #[test]
    fn caps_stdout_and_reaps_the_command() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let args = [
            "-c",
            "alias.flood=!exec /usr/bin/head -c 1048577 /dev/zero",
            "flood",
        ]
        .map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &Cancel::new()),
            Err(SyncError::Git(GitError::Process(
                ProcessError::OutputLimit(Stream::Stdout)
            )))
        ));
    }
}
