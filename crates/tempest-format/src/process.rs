use std::{ffi::OsStr, fmt, time::Duration};

#[cfg(all(unix, test))]
use std::{io, thread, time::Instant};

use tempest_process::{Limits, ProcessError, Spec, Termination, collect};

use crate::{ResolvedTool, Unavailable};

#[derive(Debug)]
pub enum ToolError {
    Unavailable(Unavailable),
    TimedOut,
    Failed { code: Option<i32>, message: String },
    Unsupported(String),
    Output(String),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => reason.fmt(f),
            Self::TimedOut => f.write_str("Tool timed out"),
            Self::Failed {
                code: Some(code),
                message,
            } => write!(f, "Tool exited with code {code}: {message}"),
            Self::Failed {
                code: None,
                message,
            }
            | Self::Unsupported(message)
            | Self::Output(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<Unavailable> for ToolError {
    fn from(reason: Unavailable) -> Self {
        Self::Unavailable(reason)
    }
}

pub(crate) struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Clone, Copy)]
struct OutputLimits {
    stdout: u64,
    stderr: u64,
}

const OUTPUT_LIMITS: OutputLimits = OutputLimits {
    stdout: 64 * 1024 * 1024,
    stderr: 1024 * 1024,
};

pub(crate) fn run(
    tool: &ResolvedTool,
    args: &[&OsStr],
    stdin: &[u8],
    timeout: Duration,
) -> Result<Output, ToolError> {
    run_with_limits(tool, args, stdin, timeout, OUTPUT_LIMITS)
}

fn run_with_limits(
    tool: &ResolvedTool,
    args: &[&OsStr],
    stdin: &[u8],
    timeout: Duration,
    limits: OutputLimits,
) -> Result<Output, ToolError> {
    let spec = Spec {
        program: tool.bin.clone(),
        args: args.iter().map(|arg| arg.to_os_string()).collect(),
        cwd: tool.cwd.clone(),
        env: vec![("PATH".into(), tool.path_env.clone())],
        env_remove: vec![],
    };
    let limits = Limits {
        stdout: limits.stdout,
        stderr: limits.stderr,
    };
    let output = collect(&spec, stdin, timeout, limits, Termination::Immediate).map_err(
        |error| match error {
            ProcessError::TimedOut => ToolError::TimedOut,
            error => ToolError::Failed {
                code: None,
                message: error.to_string(),
            },
        },
    )?;
    Ok(Output {
        code: output.code,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    use super::*;

    fn stub(root: &Path, script: &str) -> ResolvedTool {
        let cwd = root.canonicalize().unwrap();
        let bin = cwd.join("test-tool");
        fs::write(
            &bin,
            format!("#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\n{script}\n"),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        // A newly written executable can take seconds to start under load on
        // macOS, so pay that cost here rather than inside a test deadline.
        let warm = std::process::Command::new(&bin).arg("--warm").status();
        assert!(warm.unwrap().success());
        ResolvedTool {
            bin,
            cwd,
            path_env: "/usr/bin:/bin".into(),
        }
    }

    #[test]
    fn large_input_and_output_do_not_deadlock() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            "/usr/bin/head -c 1048576 /dev/zero >&2\n/bin/cat",
        );
        let input = vec![b'a'; 4 * 1024 * 1024];
        let output = run(&tool, &[], &input, Duration::from_secs(3)).unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, input);
        assert_eq!(output.stderr, vec![0; OUTPUT_LIMITS.stderr as usize]);
    }

    fn child_pid(root: &Path) -> libc::pid_t {
        let marker = root.join("child.pid");
        let started = Instant::now();
        loop {
            if let Some(pid) = fs::read_to_string(&marker)
                .ok()
                .and_then(|text| text.trim().parse::<libc::pid_t>().ok())
                .filter(|&pid| pid > 0)
            {
                return pid;
            }
            assert!(
                started.elapsed() < Duration::from_millis(2500),
                "test tool did not publish a descendant PID in {}",
                marker.display()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn descendant_is_gone(pid: libc::pid_t) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(2) {
            if unsafe { libc::kill(pid, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Clean up the fixture process even when an assertion is about to fail.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        false
    }

    fn assert_oversized_output_fails(script: &str, stream: &str) {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            &format!("/bin/sleep 60 &\nprintf '%s' \"$!\" > child.pid\n{script}\nwait"),
        );
        let limits = OutputLimits {
            stdout: 32,
            stderr: 64,
        };
        let result = run_with_limits(&tool, &[], &[], Duration::from_secs(3), limits);
        assert!(
            descendant_is_gone(child_pid(dir.path())),
            "process group descendant survived"
        );
        let Err(error) = result else {
            panic!("accepted oversized {stream}");
        };
        assert!(
            matches!(&error, ToolError::Failed { code: None, message } if message.contains(stream)),
            "expected a failure for excessive {stream}, got {error:?}"
        );
    }

    #[test]
    fn oversized_stdout_kills_the_process_group() {
        assert_oversized_output_fails("/usr/bin/head -c 33 /dev/zero", "stdout");
    }

    #[test]
    fn oversized_stderr_kills_the_process_group() {
        assert_oversized_output_fails("/usr/bin/head -c 65 /dev/zero >&2", "stderr");
    }

    #[test]
    fn timeout_kills_the_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            "/bin/sleep 60 &\nprintf '%s' \"$!\" > child.pid\nwait",
        );
        let started = Instant::now();
        let timeout = Duration::from_secs(3);
        let (pid, result) = thread::scope(|scope| {
            let job = scope.spawn(|| run(&tool, &[], &[], timeout));
            let pid = child_pid(dir.path());
            (pid, job.join().unwrap())
        });
        let elapsed = started.elapsed();
        assert!(descendant_is_gone(pid), "process group descendant survived");
        assert!(matches!(result, Err(ToolError::TimedOut)));
        assert!(elapsed < timeout * 5);
    }

    #[test]
    fn exited_leader_with_a_background_child_returns() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            "/bin/sleep 60 &\nprintf '%s' \"$!\" > child.pid\nexit 0",
        );
        let timeout = Duration::from_secs(3);
        let started = Instant::now();
        let result = run(&tool, &[], &[], timeout);
        let elapsed = started.elapsed();
        let gone = descendant_is_gone(child_pid(dir.path()));
        assert_eq!(result.unwrap().code, Some(0));
        assert!(gone);
        assert!(elapsed < timeout * 5);
    }

    #[test]
    fn nonzero_exit_keeps_the_code_and_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(dir.path(), "printf 'reason\\n' >&2\nexit 7");
        let output = run(&tool, &[], &[], Duration::from_secs(2)).unwrap();
        assert_eq!(output.code, Some(7));
        assert_eq!(output.stderr, b"reason\n");
    }

    #[test]
    fn child_runs_in_the_package_directory_with_the_given_path() {
        let dir = tempfile::Builder::new()
            .prefix("Tempest Dự án thử ")
            .tempdir()
            .unwrap();
        let mut tool = stub(dir.path(), "pwd\nprintf '%s\\n' \"$PATH\"");
        tool.path_env = "/some/path:/usr/bin:/bin".into();
        let output = run(&tool, &[], &[], Duration::from_secs(2)).unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "{}\n{}\n",
                tool.cwd.display(),
                tool.path_env.to_str().unwrap()
            )
        );
    }

    #[test]
    fn stub_that_never_reads_stdin_does_not_hang_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(dir.path(), "/bin/sleep 1");
        let started = Instant::now();
        let timeout = Duration::from_millis(250);
        let result = run(&tool, &[], &vec![0; 4 * 1024 * 1024], timeout);
        assert!(matches!(result, Err(ToolError::TimedOut)));
        assert!(started.elapsed() < timeout * 5);
    }

    #[test]
    fn missing_binary_is_a_failed_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let mut tool = stub(dir.path(), "exit 0");
        tool.bin = dir.path().join("missing");
        let result = run(&tool, &[], &[], Duration::from_secs(2));
        assert!(
            matches!(result, Err(ToolError::Failed { code: None, message }) if !message.is_empty())
        );
    }
}
