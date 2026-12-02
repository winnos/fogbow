use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    time::Duration,
};

use tempest_process::{
    Collected, Limits, ProcessError, Running, Spec, Termination, collect_with_cancel_check, spawn,
};
use tempest_project::TrustStore;

use crate::{Cancel, GitError};

const FIXED_ARGS: &[&str] = &[
    "--literal-pathspecs",
    "-c",
    "core.quotepath=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.suppressBlankEmpty=false",
];
const FIXED_ENV: &[(&str, &str)] = &[
    ("LC_ALL", "C"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_PAGER", "cat"),
];
const LIMITS: Limits = Limits {
    stdout: 64 * 1024 * 1024,
    stderr: 1024 * 1024,
};

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Read,
    Write,
}

impl Mode {
    fn policy(self) -> (Duration, Termination) {
        match self {
            Self::Read => (Duration::from_secs(30), Termination::Immediate),
            Self::Write => (Duration::from_secs(120), Termination::Graceful),
        }
    }
}

pub(crate) struct Git {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub worktree: PathBuf,
    pub project_root: PathBuf,
    pub trust_directory: PathBuf,
    pub path_env: OsString,
    #[cfg(test)]
    pub extra_env: Vec<(OsString, OsString)>,
}

impl Git {
    pub(crate) fn invoke(
        &self,
        args: &[OsString],
        stdin: &[u8],
        mode: Mode,
        timeout: Option<Duration>,
    ) -> Result<Vec<u8>, GitError> {
        self.invoke_with_env(args, stdin, mode, timeout, &[])
    }

    pub(crate) fn invoke_with_env(
        &self,
        args: &[OsString],
        stdin: &[u8],
        mode: Mode,
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
    ) -> Result<Vec<u8>, GitError> {
        self.invoke_with_env_cancellable(args, stdin, mode, timeout, extra, None)
    }

    pub(crate) fn invoke_with_env_cancellable(
        &self,
        args: &[OsString],
        stdin: &[u8],
        mode: Mode,
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
        cancel: Option<&Cancel>,
    ) -> Result<Vec<u8>, GitError> {
        successful_stdout(self.invoke_raw_with_env(args, stdin, mode, timeout, extra, cancel)?)
    }

    pub(crate) fn invoke_write(
        &self,
        args: &[OsString],
        stdin: &[u8],
        timeout: Option<Duration>,
        cancel: Option<&Cancel>,
    ) -> Result<Vec<u8>, GitError> {
        successful_stdout(self.invoke_raw_with_env(
            args,
            stdin,
            Mode::Write,
            timeout,
            &[],
            cancel,
        )?)
    }

    pub(crate) fn invoke_read(
        &self,
        args: &[OsString],
        stdin: &[u8],
        timeout: Option<Duration>,
        cancel: &Cancel,
    ) -> Result<Vec<u8>, GitError> {
        successful_stdout(self.invoke_read_raw(args, stdin, timeout, Some(cancel))?)
    }

    pub(crate) fn invoke_read_raw(
        &self,
        args: &[OsString],
        stdin: &[u8],
        timeout: Option<Duration>,
        cancel: Option<&Cancel>,
    ) -> Result<Collected, GitError> {
        self.invoke_raw_with_env(args, stdin, Mode::Read, timeout, &[], cancel)
    }

    /// Collect stdout, stderr and the raw exit code for callers that interpret nonzero exits.
    pub(crate) fn invoke_raw(
        &self,
        args: &[OsString],
        stdin: &[u8],
        mode: Mode,
        timeout: Option<Duration>,
    ) -> Result<Collected, GitError> {
        self.invoke_raw_with_env(args, stdin, mode, timeout, &[], None)
    }

    pub(crate) fn invoke_raw_with_env(
        &self,
        args: &[OsString],
        stdin: &[u8],
        mode: Mode,
        timeout: Option<Duration>,
        extra: &[(&str, &OsStr)],
        cancel: Option<&Cancel>,
    ) -> Result<Collected, GitError> {
        let spec = self.spec(args, mode, extra);
        let (default_timeout, termination) = mode.policy();
        self.preflight()?;
        let output = collect_with_cancel_check(
            &spec,
            stdin,
            timeout.unwrap_or(default_timeout),
            LIMITS,
            termination,
            &|| cancel.is_some_and(Cancel::is_cancelled),
        )
        .map_err(|error| match error {
            ProcessError::TimedOut => GitError::TimedOut,
            _ => GitError::Process(error),
        })?;
        if output.code != Some(0)
            && String::from_utf8_lossy(&output.stderr).contains("detected dubious ownership")
        {
            return Err(GitError::UnsafeDirectory);
        }
        Ok(output)
    }

    pub(crate) fn stream(
        &self,
        args: &[OsString],
        extra: &[(&str, &OsStr)],
    ) -> Result<Running, GitError> {
        self.preflight()?;
        spawn(&self.spec(args, Mode::Write, extra)).map_err(GitError::Process)
    }

    fn preflight(&self) -> Result<(), GitError> {
        let trust = TrustStore::load(&self.trust_directory);
        if !trust.is_trusted(&self.project_root) {
            return Err(GitError::Untrusted);
        }
        for root in [&self.cwd, &self.worktree] {
            if !trust.is_trusted(root) {
                return Err(GitError::UntrustedWorktree(root.clone()));
            }
        }
        Ok(())
    }

    fn spec(&self, args: &[OsString], mode: Mode, extra: &[(&str, &OsStr)]) -> Spec {
        spec(
            &self.program,
            &self.cwd,
            &self.path_env,
            args,
            mode,
            extra,
            #[cfg(test)]
            &self.extra_env,
        )
    }
}

fn successful_stdout(output: Collected) -> Result<Vec<u8>, GitError> {
    if output.code == Some(0) {
        Ok(output.stdout)
    } else {
        Err(GitError::Failed {
            code: output.code,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

pub(crate) fn spec(
    program: &Path,
    cwd: &Path,
    path_env: &OsStr,
    args: &[OsString],
    mode: Mode,
    extra: &[(&str, &OsStr)],
    #[cfg(test)] test_env: &[(OsString, OsString)],
) -> Spec {
    let mut env: Vec<_> = FIXED_ENV
        .iter()
        .map(|&(name, value)| (OsString::from(name), OsString::from(value)))
        .collect();
    env.push(("PATH".into(), path_env.to_owned()));
    if matches!(mode, Mode::Read) {
        env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    }
    #[cfg(test)]
    env.extend(test_env.iter().cloned());
    env.extend(
        extra
            .iter()
            .map(|&(name, value)| (name.into(), value.into())),
    );

    let env_remove = env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| scrubbed(name) && !env.iter().any(|(set, _)| set == name))
        .collect();
    Spec {
        program: program.to_owned(),
        args: FIXED_ARGS
            .iter()
            .copied()
            .map(OsString::from)
            .chain(args.iter().cloned())
            .collect(),
        cwd: cwd.to_owned(),
        env,
        env_remove,
    }
}

fn scrubbed(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"GIT_")
        && !matches!(
            name,
            b"GIT_CONFIG_GLOBAL" | b"GIT_CONFIG_SYSTEM" | b"GIT_CONFIG_NOSYSTEM"
        )
        && !name.starts_with(b"GIT_AUTHOR_")
        && !name.starts_with(b"GIT_COMMITTER_")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{
        Repository, discover,
        test_support::{Fixture, SleepingHook},
    };

    fn open(fixture: &Fixture, extra: &[(&str, &str)]) -> Result<Repository, GitError> {
        let env = fixture
            .environment()
            .into_iter()
            .chain(extra.iter().map(|&(key, value)| (key.into(), value.into())));
        Repository::open_inner(
            discover(&fixture.root).unwrap(),
            &fixture.root,
            &fixture.trust(&fixture.root),
            &env::var_os("PATH").unwrap(),
            env.collect(),
        )
    }

    #[test]
    fn reports_git_ownership_rejection() {
        let fixture = Fixture::new();
        assert!(matches!(
            open(&fixture, &[("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")]),
            Err(GitError::UnsafeDirectory)
        ));
    }

    #[test]
    fn fixed_settings_and_environment_allowlist() {
        let fixture = Fixture::new();
        let repo = open(&fixture, &[]).unwrap();
        let args = ["status"].map(OsString::from);
        let read = repo.git.spec(&args, Mode::Read, &[]);
        assert_eq!(
            read.args,
            [
                "--literal-pathspecs",
                "-c",
                "core.quotepath=false",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "-c",
                "diff.suppressBlankEmpty=false",
                "status",
            ]
        );
        let mut expected = vec![
            ("LC_ALL".into(), "C".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_PAGER".into(), "cat".into()),
            ("PATH".into(), env::var_os("PATH").unwrap()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ];
        expected.extend(fixture.environment());
        assert_eq!(read.env, expected);
        expected.remove(4);
        assert_eq!(repo.git.spec(&args, Mode::Write, &[]).env, expected);
        assert!(matches!(
            Mode::Read.policy(),
            (timeout, Termination::Immediate) if timeout == Duration::from_secs(30)
        ));
        assert!(matches!(
            Mode::Write.policy(),
            (timeout, Termination::Graceful) if timeout == Duration::from_secs(120)
        ));
        for name in [
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_AUTHOR_NAME",
            "GIT_COMMITTER_DATE",
            "HOME",
        ] {
            assert!(!scrubbed(OsStr::new(name)), "{name}");
        }
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_PREFIX",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_QUARANTINE_PATH",
            "GIT_NAMESPACE",
            "GIT_CEILING_DIRECTORIES",
            "GIT_EXTERNAL_DIFF",
            "GIT_EXEC_PATH",
            "GIT_OPTIONAL_LOCKS",
        ] {
            assert!(scrubbed(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn passes_stdin_and_returns_raw_nonzero_exit() {
        let fixture = Fixture::new();
        let repo = open(&fixture, &[]).unwrap();
        let input = b"contents\0from stdin\n";
        fs::write(fixture.root.join("original"), input).unwrap();
        fs::write(fixture.root.join("changed"), "different").unwrap();
        let hash = repo
            .git
            .invoke(
                &["hash-object", "--stdin"].map(OsString::from),
                input,
                Mode::Read,
                None,
            )
            .unwrap();
        assert_eq!(hash, fixture.git(&["hash-object", "original"]));
        let args = ["diff", "--no-index", "--", "original", "changed"].map(OsString::from);
        let output = repo.git.invoke_raw(&args, &[], Mode::Read, None).unwrap();
        assert_eq!(output.code, Some(1));
        assert!(
            output
                .stdout
                .starts_with(b"diff --git a/original b/changed\n")
        );
        assert!(matches!(
            repo.git.invoke(&args, &[], Mode::Read, None),
            Err(GitError::Failed { code: Some(1), .. })
        ));
    }

    #[test]
    fn accepts_a_per_call_timeout() {
        let fixture = Fixture::new();
        let repo = open(&fixture, &[]).unwrap();
        assert!(matches!(
            repo.git.invoke(
                &["-c", "alias.wait=!/bin/sleep 2", "wait"].map(OsString::from),
                &[],
                Mode::Read,
                Some(Duration::from_millis(50)),
            ),
            Err(GitError::TimedOut)
        ));
    }

    #[test]
    fn a_cancelled_read_kills_the_child_and_reports_interruption() {
        let fixture = Fixture::new();
        let repo = open(&fixture, &[]).unwrap();
        let child = SleepingHook::watch_pid(fixture.root.join(".git/cancelled-read.pid"));
        let args = [
            "-c",
            "alias.wait=!printf '%s\\n' \"$$\" > .git/cancelled-read.pid; exec /bin/sleep 30",
            "wait",
        ]
        .map(OsString::from);
        let cancel = Cancel::new();
        let result = child.cancel_while_running(&cancel, || {
            repo.git
                .invoke_read(&args, &[], Some(Duration::from_secs(10)), &cancel)
        });
        assert!(
            matches!(
                result,
                Err(GitError::Process(ProcessError::Io(ref error)))
                    if error.kind() == std::io::ErrorKind::Interrupted
            ),
            "{result:?}"
        );
    }
}

#[cfg(test)]
mod sequence_tests {
    use super::*;
    use crate::{
        GitError, MergeMode, Sequence, SequenceOutcome,
        test_support::{Fixture, SleepingHook},
    };
    use std::fs;

    #[test]
    fn explicit_environment_survives_the_scrub() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let args = ["var", "GIT_EDITOR"].map(OsString::from);
        let extra = [("GIT_EDITOR", OsStr::new("tempest-test-editor"))];
        assert!(scrubbed(OsStr::new("GIT_EDITOR")));
        assert_eq!(
            repo.git
                .invoke_with_env(&args, &[], Mode::Read, None, &extra)
                .unwrap(),
            b"tempest-test-editor\n"
        );
    }

    #[test]
    fn merge_hook_timeout_kills_its_descendant_and_reports_the_sequence() {
        let _lock = crate::lock_hook_fixture();
        let fixture = Fixture::new();
        fs::write(fixture.root.join("f"), "base\n").unwrap();
        fixture.commit_all("base");
        fixture.git(&["switch", "-c", "other"]);
        fs::write(fixture.root.join("f"), "other\n").unwrap();
        fixture.commit_all("other");
        fixture.git(&["switch", "main"]);
        let repo = fixture.open(&fixture.root);
        let hook = SleepingHook::install(&fixture, "pre-merge-commit", "");
        let outcome = repo.merge(
            "other",
            MergeMode::NoFastForward,
            Some(Duration::from_secs(1)),
        );
        hook.assert_gone();
        assert!(
            matches!(outcome, SequenceOutcome::Failed(GitError::TimedOut)),
            "{outcome:?}"
        );
        assert!(!fixture.root.join(".git/index.lock").exists());
        assert_eq!(repo.sequence().unwrap(), Sequence::None);
    }
}
