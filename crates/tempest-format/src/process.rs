use std::{
    ffi::OsStr,
    fmt, io,
    io::{Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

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

pub(crate) fn run(
    tool: &ResolvedTool,
    args: &[&OsStr],
    stdin: &[u8],
    timeout: Duration,
) -> Result<Output, ToolError> {
    let started = Instant::now();
    let mut command = Command::new(&tool.bin);
    command
        .args(args)
        .current_dir(&tool.cwd)
        .env("PATH", &tool.path_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(io_failure)?;
    let mut input = child.stdin.take().expect("piped stdin");
    let stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdin = stdin.to_vec();
    let writer = thread::spawn(move || match input.write_all(&stdin) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    });
    let stdout = thread::spawn(move || drain(stdout_pipe));
    let stderr = thread::spawn(move || drain(stderr_pipe));

    let status = wait_for_exit(&mut child, started, timeout);
    stop_process_group(&mut child, status.is_err());
    // The same deadline applies if a descendant has inherited one of the pipes.
    let status = status?;
    while !(writer.is_finished() && stdout.is_finished() && stderr.is_finished()) {
        if !pause(started, timeout) {
            return Err(ToolError::TimedOut);
        }
    }
    join(writer)?;
    Ok(Output {
        code: status.code(),
        stdout: join(stdout)?,
        stderr: join(stderr)?,
    })
}

fn wait_for_exit(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> Result<ExitStatus, ToolError> {
    loop {
        if let Some(status) = child.try_wait().map_err(io_failure)? {
            return Ok(status);
        }
        if !pause(started, timeout) {
            return Err(ToolError::TimedOut);
        }
    }
}

fn stop_process_group(child: &mut Child, running: bool) {
    // The group's ID is the leader's PID, even after reaping the leader.
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    if running {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn pause(started: Instant, timeout: Duration) -> bool {
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return false;
    }
    thread::sleep(remaining.min(Duration::from_millis(5)));
    true
}

fn drain(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn join<T>(handle: JoinHandle<io::Result<T>>) -> Result<T, ToolError> {
    handle
        .join()
        .map_err(|_| ToolError::Failed {
            code: None,
            message: "Tool I/O thread panicked".into(),
        })?
        .map_err(io_failure)
}

fn io_failure(error: io::Error) -> ToolError {
    ToolError::Failed {
        code: None,
        message: error.to_string(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    use super::*;

    fn stub(root: &Path, script: &str) -> ResolvedTool {
        let cwd = root.canonicalize().unwrap();
        let bin = cwd.join("test-tool");
        fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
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
            "/usr/bin/head -c 4194304 /dev/zero >&2\n/bin/cat",
        );
        let input = vec![b'a'; 4 * 1024 * 1024];
        let output = run(&tool, &[], &input, Duration::from_secs(3)).unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, input);
        assert_eq!(output.stderr, vec![0; input.len()]);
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
