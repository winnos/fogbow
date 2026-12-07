//! Resolve the PATH configured by a user's interactive login shell.
use std::{
    ffi::OsString, os::unix::ffi::OsStringExt, path::Path, sync::atomic::AtomicBool, time::Duration,
};

use fogbow_process::{Limits, Spec, Termination, collect_cancellable};

pub(crate) const DEADLINE: Duration = Duration::from_secs(5);

const START: &[u8] = b"\n__FOGBOW_PATH__";
const END: &[u8] = b"__FOGBOW_PATH__\n";
const LEGACY_RESOLVING_ENV: &str = "TEMPEST_RESOLVING_ENVIRONMENT";

#[cfg(test)]
#[path = "legacy_shell_env_tests.rs"]
mod legacy_shell_env_tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Resolution {
    pub path: OsString,
    pub used_fallback: bool,
}

fn path_command(shell: &Path, home: &Path) -> Spec {
    Spec {
        program: shell.to_owned(),
        args: [
            "-i",
            "-l",
            "-c",
            r#"printf '\n__FOGBOW_PATH__%s__FOGBOW_PATH__\n' "$PATH""#,
        ]
        .map(OsString::from)
        .into(),
        cwd: home.to_owned(),
        env: vec![
            ("FOGBOW_RESOLVING_ENVIRONMENT".into(), "1".into()),
            (LEGACY_RESOLVING_ENV.into(), "1".into()),
        ],
        env_remove: vec![],
    }
}

fn parse(stdout: &[u8]) -> Option<OsString> {
    let start = stdout
        .windows(START.len())
        .rposition(|bytes| bytes == START)?
        + START.len();
    let rest = &stdout[start..];
    let end = rest.windows(END.len()).position(|bytes| bytes == END)?;
    let path = &rest[..end];
    if path.is_empty() || path.contains(&0) {
        return None;
    }
    Some(OsString::from_vec(path.into()))
}

pub(crate) fn resolve(
    shell: &Path,
    home: Option<&Path>,
    fallback: OsString,
    deadline: Duration,
    cancelled: &AtomicBool,
) -> Resolution {
    let path = home.and_then(|home| {
        let output = collect_cancellable(
            &path_command(shell, home),
            &[],
            deadline,
            Limits {
                stdout: 64 * 1024,
                stderr: 64 * 1024,
            },
            Termination::Immediate,
            cancelled,
        )
        .ok()?;
        (output.code == Some(0))
            .then(|| parse(&output.stdout))
            .flatten()
    });
    match path {
        Some(path) => Resolution {
            path,
            used_fallback: false,
        },
        None => Resolution {
            path: fallback,
            used_fallback: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, thread, time::Instant};

    use super::*;

    struct Shell {
        dir: tempfile::TempDir,
        executable: PathBuf,
    }

    impl Shell {
        fn new(body: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let executable = dir.path().join("shell");
            fs::write(
                &executable,
                format!("#!/bin/sh\nprintf '%s\\n' \"$$\" > shell.pid\n{body}\n"),
            )
            .unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir, executable }
        }

        fn resolve(&self, timeout: Duration) -> Resolution {
            resolve(
                &self.executable,
                Some(self.dir.path()),
                "/fallback".into(),
                timeout,
                &AtomicBool::new(false),
            )
        }

        fn pids(&self) -> impl Iterator<Item = libc::pid_t> {
            let read = |name| {
                let pid: libc::pid_t = fs::read_to_string(self.dir.path().join(name))
                    .ok()?
                    .trim_end()
                    .parse()
                    .ok()?;
                (pid > 1).then_some(pid)
            };
            read("shell.pid")
                .into_iter()
                .flat_map(|pid| [pid, -pid])
                .chain(read("child.pid"))
        }

        fn assert_gone(&self, expected: usize) {
            let pids = self.pids().collect::<Vec<_>>();
            assert_eq!(pids.len(), expected);
            let deadline = Instant::now() + Duration::from_secs(2);
            for pid in pids {
                loop {
                    if unsafe { libc::kill(pid, 0) } == -1
                        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                    {
                        break;
                    }
                    assert!(Instant::now() < deadline, "test shell PID {pid} survived");
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            if thread::panicking() {
                for pid in self.pids() {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
    }

    #[test]
    fn the_path_is_read_between_the_markers_despite_profile_output() {
        assert_eq!(
            parse(b"hello\n__FOGBOW_PATH__/usr/bin:/my path__FOGBOW_PATH__\nbye\n"),
            Some("/usr/bin:/my path".into()),
        );
        assert_eq!(parse(b"\n__FOGBOW_PATH__/missing-end"), None);
    }

    #[test]
    fn a_shell_that_prints_no_marker_falls_back() {
        let shell = Shell::new("printf 'profile noise'");
        let result = shell.resolve(DEADLINE);
        shell.assert_gone(2);
        assert_eq!(
            result,
            Resolution {
                path: "/fallback".into(),
                used_fallback: true
            }
        );
    }

    #[test]
    fn an_interactive_rc_path_is_found() {
        let shell = Shell::new(
            r#"[ "$1" = -i ] && [ "$2" = -l ] && [ "$3" = -c ] || exit 2
[ "$FOGBOW_RESOLVING_ENVIRONMENT" = 1 ] || exit 3
printf 'profile noise'
export PATH="/nvm/version/bin:/usr/bin"
eval "$4""#,
        );
        let result = shell.resolve(DEADLINE);
        shell.assert_gone(2);
        assert_eq!(
            result,
            Resolution {
                path: "/nvm/version/bin:/usr/bin".into(),
                used_fallback: false
            }
        );
    }

    #[test]
    fn a_shell_that_outlives_the_deadline_falls_back_and_is_gone() {
        let shell = Shell::new(
            r#"/bin/sleep 60 &
printf '%s\n' "$!" > child.pid
wait"#,
        );
        let start = Instant::now();
        let result = shell.resolve(DEADLINE);
        let elapsed = start.elapsed();
        shell.assert_gone(3);
        assert!(elapsed < Duration::from_secs(7), "lookup took {elapsed:?}");
        assert_eq!(
            result,
            Resolution {
                path: "/fallback".into(),
                used_fallback: true
            }
        );
    }
}
