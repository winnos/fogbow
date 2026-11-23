use std::{
    ffi::OsStr,
    fmt, io,
    io::{Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, Sender},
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
    let (overflow_tx, overflow_rx) = mpsc::channel();
    let stdout_overflow = overflow_tx.clone();
    let stdout =
        thread::spawn(move || drain(stdout_pipe, limits.stdout, "stdout", stdout_overflow));
    let stderr = thread::spawn(move || drain(stderr_pipe, limits.stderr, "stderr", overflow_tx));

    let status = wait_for_exit(&mut child, started, timeout, &overflow_rx);
    stop_process_group(&mut child, status.is_err());
    // The same deadline applies if a descendant has inherited one of the pipes.
    let status = status?;
    while !(writer.is_finished() && stdout.is_finished() && stderr.is_finished()) {
        check_overflow(&overflow_rx)?;
        if !pause(started, timeout) {
            return Err(ToolError::TimedOut);
        }
    }
    let stdout = join(stdout)?;
    let stderr = join(stderr)?;
    join(writer)?;
    Ok(Output {
        code: status.code(),
        stdout,
        stderr,
    })
}

fn wait_for_exit(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
    overflow: &Receiver<&'static str>,
) -> Result<ExitStatus, ToolError> {
    loop {
        check_overflow(overflow)?;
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

fn drain(
    mut pipe: impl Read,
    limit: u64,
    stream: &'static str,
    overflow: Sender<&'static str>,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if pipe.by_ref().take(limit).read_to_end(&mut bytes)? == limit as usize {
        match pipe.read_exact(&mut [0]) {
            Ok(()) => {
                let _ = overflow.send(stream);
                return Err(output_limit_error(stream));
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
            Err(error) => return Err(error),
        }
    }
    Ok(bytes)
}

fn check_overflow(overflow: &Receiver<&'static str>) -> Result<(), ToolError> {
    if let Ok(stream) = overflow.try_recv() {
        return Err(io_failure(output_limit_error(stream)));
    }
    Ok(())
}

fn output_limit_error(stream: &str) -> io::Error {
    io::Error::other(format!("Tool {stream} exceeded its output limit"))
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
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::OnceLock,
    };

    use super::*;

    // macOS checks every newly written executable before its first run, one file at
    // a time across the system, 0.15 s idle and seconds under load. A fresh tool
    // executable per test spent the tests' deadlines in that queue. Every stub runs
    // this one launcher instead, which hands the test's script in its working
    // directory to /bin/sh, so only the launcher's own first run is checked.
    fn launcher() -> PathBuf {
        static LAUNCHER: OnceLock<PathBuf> = OnceLock::new();
        LAUNCHER
            .get_or_init(|| {
                const SOURCE: &str = "#!/bin/sh\nexec /bin/sh ./test-tool \"$@\"\n";
                let path = std::env::temp_dir().join("tempest-format-tool-launcher");
                let current = fs::metadata(&path)
                    .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
                    && fs::read_to_string(&path).is_ok_and(|text| text == SOURCE);
                if !current {
                    let partial = path.with_extension(std::process::id().to_string());
                    fs::write(&partial, SOURCE).unwrap();
                    fs::set_permissions(&partial, fs::Permissions::from_mode(0o755)).unwrap();
                    fs::rename(&partial, &path).unwrap();
                }
                path
            })
            .clone()
    }

    fn stub(root: &Path, script: &str) -> ResolvedTool {
        let cwd = root.canonicalize().unwrap();
        fs::write(cwd.join("test-tool"), format!("{script}\n")).unwrap();
        ResolvedTool {
            bin: launcher(),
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
