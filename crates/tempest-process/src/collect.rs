#[cfg(target_os = "macos")]
use crate::{PipedChild, SpawnStdin, spawn_clean};
#[cfg(not(unix))]
use std::process::Child;
#[cfg(not(target_os = "macos"))]
use std::process::Stdio;
use std::{
    io,
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::Arc,
};

use crate::{ProcessError, Spec, Stream};

#[derive(Clone, Copy)]
pub struct Limits {
    pub stdout: u64,
    pub stderr: u64,
}

#[derive(Clone, Copy)]
pub enum Termination {
    /// Kill the process group immediately.
    Immediate,
    /// On Unix, allow a two-second SIGTERM grace period before SIGKILL.
    Graceful,
}

#[derive(Debug)]
pub struct Collected {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Collect a child's output within the supplied deadline and output limits.
///
/// Setting and removing the same environment variable is a programming error.
pub fn collect(
    spec: &Spec,
    stdin: &[u8],
    timeout: Duration,
    limits: Limits,
    termination: Termination,
) -> Result<Collected, ProcessError> {
    collect_cancellable(
        spec,
        stdin,
        timeout,
        limits,
        termination,
        &AtomicBool::new(false),
    )
}

/// Collect output like [`collect`]. Cancellation terminates and reaps the child
/// using the supplied termination policy, then returns an interrupted I/O error.
pub fn collect_cancellable(
    spec: &Spec,
    stdin: &[u8],
    timeout: Duration,
    limits: Limits,
    termination: Termination,
    cancelled: &AtomicBool,
) -> Result<Collected, ProcessError> {
    collect_with_cancel_check(spec, stdin, timeout, limits, termination, &|| {
        cancelled.load(Ordering::Acquire)
    })
}

/// Collect output while polling the caller's cancellation signal.
///
/// Cancellation uses the supplied termination policy, reaps the child, and
/// returns an interrupted I/O error.
pub fn collect_with_cancel_check(
    spec: &Spec,
    stdin: &[u8],
    timeout: Duration,
    limits: Limits,
    termination: Termination,
    cancelled: &dyn Fn() -> bool,
) -> Result<Collected, ProcessError> {
    check_cancelled(cancelled)?;
    let started = Instant::now();
    #[cfg(unix)]
    let (wake, stop) = UnixStream::pair().map_err(ProcessError::Io)?;
    #[cfg(unix)]
    let wake = WakeOnDrop(wake);
    #[cfg(target_os = "macos")]
    let (child, input, stdout_pipe, stderr_pipe) = {
        let (input, child_stdin) = UnixStream::pair().map_err(ProcessError::Io)?;
        let PipedChild {
            pid,
            stdout,
            stderr,
            ..
        } = spawn_clean(spec, SpawnStdin::Fd(child_stdin.into())).map_err(ProcessError::Spawn)?;
        (
            pid,
            input,
            io::PipeReader::from(stdout),
            io::PipeReader::from(stderr),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (mut child, input, stdout_pipe, stderr_pipe) = {
        #[cfg(unix)]
        use std::os::unix::process::CommandExt;

        let mut command = spec.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(ProcessError::Spawn)?;
        let input = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        (child, input, stdout, stderr)
    };
    let stdin = stdin.to_vec();
    #[cfg(unix)]
    let stop = Arc::new(stop);
    #[cfg(target_os = "macos")]
    let input = WakeOnDrop(input);
    #[cfg(unix)]
    let writer = if stdin.is_empty() {
        drop(input);
        None
    } else {
        let stop = Arc::clone(&stop);
        Some(thread::spawn(move || {
            let mut input = input;
            #[cfg(target_os = "macos")]
            let input = &mut input.0;
            #[cfg(not(target_os = "macos"))]
            let input = &mut input;
            write_stdin(input, &stdin, &stop)
        }))
    };
    #[cfg(not(unix))]
    let mut input = input;
    #[cfg(not(unix))]
    let writer = Some(thread::spawn(move || match input.write_all(&stdin) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(ProcessError::Io),
    }));
    let (overflow_tx, overflow_rx) = mpsc::channel();
    let stdout_overflow = overflow_tx.clone();
    #[cfg(unix)]
    let stdout = {
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            drain(
                stdout_pipe,
                limits.stdout,
                Stream::Stdout,
                stdout_overflow,
                &stop,
            )
        })
    };
    #[cfg(unix)]
    let stderr = thread::spawn(move || {
        drain(
            stderr_pipe,
            limits.stderr,
            Stream::Stderr,
            overflow_tx,
            &stop,
        )
    });
    #[cfg(not(unix))]
    let stdout =
        thread::spawn(move || drain(stdout_pipe, limits.stdout, Stream::Stdout, stdout_overflow));
    #[cfg(not(unix))]
    let stderr =
        thread::spawn(move || drain(stderr_pipe, limits.stderr, Stream::Stderr, overflow_tx));

    #[cfg(unix)]
    let pid = child.id();
    let result = match wait_for_exit(
        #[cfg(unix)]
        pid,
        #[cfg(not(unix))]
        &mut child,
        started,
        timeout,
        &overflow_rx,
        cancelled,
    ) {
        // A failed OS wait may mean the leader was already reaped.
        Err(ProcessError::Io(error)) if error.kind() != io::ErrorKind::Interrupted => {
            return Err(ProcessError::Io(error));
        }
        result => result,
    };
    #[cfg(unix)]
    stop_process_group(pid, result.is_err(), termination);
    #[cfg(not(unix))]
    let _ = termination;
    #[cfg(target_os = "macos")]
    if result.is_err() {
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
    #[cfg(not(target_os = "macos"))]
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(ProcessError::Io);
    result?;
    let status = status?;
    // After the group is killed, only outside processes can keep the pipes open.
    // Drain buffered output without waiting for those processes to close them.
    #[cfg(unix)]
    drop(wake);
    while !(writer.as_ref().is_none_or(JoinHandle::is_finished)
        && stdout.is_finished()
        && stderr.is_finished())
    {
        check_cancelled(cancelled)?;
        check_overflow(&overflow_rx)?;
        if !pause(started, timeout) {
            return Err(ProcessError::TimedOut);
        }
    }
    let stdout = join(stdout)?;
    let stderr = join(stderr)?;
    if let Some(writer) = writer {
        join(writer)?;
    }
    Ok(Collected {
        code: status.code(),
        stdout,
        stderr,
    })
}

fn wait_for_exit(
    #[cfg(unix)] pid: u32,
    #[cfg(not(unix))] child: &mut Child,
    started: Instant,
    timeout: Duration,
    overflow: &Receiver<Stream>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ProcessError> {
    loop {
        check_cancelled(cancelled)?;
        check_overflow(overflow)?;
        #[cfg(unix)]
        let exited = crate::unix::observe_exit(pid, libc::WNOHANG);
        #[cfg(not(unix))]
        let exited = child.try_wait().map(|status| status.is_some());
        if exited.map_err(ProcessError::Io)? {
            return Ok(());
        }
        if !pause(started, timeout) {
            return Err(ProcessError::TimedOut);
        }
    }
}

fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), ProcessError> {
    if cancelled() {
        Err(ProcessError::Io(io::ErrorKind::Interrupted.into()))
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn stop_process_group(pid: u32, running: bool, termination: Termination) {
    use crate::unix::{KILL_GRACE, signal_group};

    if running && matches!(termination, Termination::Graceful) {
        // Keep the leader unreaped while the group has time to clean up.
        signal_group(pid, libc::SIGTERM);
        thread::sleep(KILL_GRACE);
    }
    // Descendants can keep the group and the pipes open after the leader exits.
    signal_group(pid, libc::SIGKILL);
}

fn pause(started: Instant, timeout: Duration) -> bool {
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return false;
    }
    thread::sleep(remaining.min(Duration::from_millis(5)));
    true
}

#[cfg(unix)]
struct WakeOnDrop(UnixStream);

#[cfg(unix)]
impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        // Signal the peer even if a concurrent spawn inherited a copy of this socket.
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

#[cfg(unix)]
fn write_stdin(
    input: &mut (impl Write + AsRawFd),
    mut bytes: &[u8],
    stop: &UnixStream,
) -> Result<(), ProcessError> {
    set_nonblocking(input)?;
    let mut fds = pipe_and_stop(input, libc::POLLOUT, stop);
    while !bytes.is_empty() {
        poll(&mut fds, -1)?;
        if fds[1].revents != 0 {
            break;
        }
        match input.write(bytes) {
            Ok(0) => return Err(ProcessError::Io(io::ErrorKind::WriteZero.into())),
            Ok(written) => bytes = &bytes[written..],
            Err(error) => match error.kind() {
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => continue,
                io::ErrorKind::BrokenPipe => break,
                _ => return Err(ProcessError::Io(error)),
            },
        }
    }
    Ok(())
}

#[cfg(unix)]
fn drain(
    mut pipe: impl Read + AsRawFd,
    limit: u64,
    stream: Stream,
    overflow: Sender<Stream>,
    stop: &UnixStream,
) -> Result<Vec<u8>, ProcessError> {
    set_nonblocking(&pipe)?;
    let mut fds = pipe_and_stop(&pipe, libc::POLLIN, stop);
    let mut final_bytes = None;
    let mut buffer = [0; 8192];
    let mut bytes = Vec::new();
    loop {
        let remaining = limit - bytes.len() as u64;
        if final_bytes.is_none() {
            poll(&mut fds, -1)?;
            if fds[1].revents != 0 {
                // Read only what is queued now, even if a detached writer keeps writing.
                let mut queued: libc::c_int = 0;
                if unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &raw mut queued) } == -1 {
                    return Err(ProcessError::Io(io::Error::last_os_error()));
                }
                final_bytes = Some(queued as usize);
            }
        }
        let available = final_bytes.unwrap_or(buffer.len()).min(buffer.len());
        if available == 0 {
            break;
        }
        let read_size = remaining.saturating_add(1).min(available as u64) as usize;
        match pipe.read(&mut buffer[..read_size]) {
            Ok(0) => break,
            Ok(size) if size as u64 > remaining => {
                let _ = overflow.send(stream);
                return Err(ProcessError::OutputLimit(stream));
            }
            Ok(size) => {
                bytes.extend_from_slice(&buffer[..size]);
                if let Some(queued) = &mut final_bytes {
                    *queued -= size;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if final_bytes.is_some() {
                    break;
                }
            }
            Err(error) => return Err(ProcessError::Io(error)),
        }
    }
    Ok(bytes)
}

#[cfg(unix)]
fn set_nonblocking(pipe: &impl AsRawFd) -> Result<(), ProcessError> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(ProcessError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(unix)]
fn pipe_and_stop(
    pipe: &impl AsRawFd,
    events: libc::c_short,
    stop: &UnixStream,
) -> [libc::pollfd; 2] {
    [
        libc::pollfd {
            fd: pipe.as_raw_fd(),
            events,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ]
}

#[cfg(unix)]
fn poll(fds: &mut [libc::pollfd; 2], timeout: libc::c_int) -> Result<(), ProcessError> {
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(ProcessError::Io(error));
        }
    }
}

#[cfg(not(unix))]
fn drain(
    mut pipe: impl Read,
    limit: u64,
    stream: Stream,
    overflow: Sender<Stream>,
) -> Result<Vec<u8>, ProcessError> {
    let mut bytes = Vec::new();
    let read = pipe
        .by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(ProcessError::Io)?;
    if read as u64 == limit {
        match pipe.read_exact(&mut [0]) {
            Ok(()) => {
                let _ = overflow.send(stream);
                return Err(ProcessError::OutputLimit(stream));
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
            Err(error) => return Err(ProcessError::Io(error)),
        }
    }
    Ok(bytes)
}

fn check_overflow(overflow: &Receiver<Stream>) -> Result<(), ProcessError> {
    if let Ok(stream) = overflow.try_recv() {
        return Err(ProcessError::OutputLimit(stream));
    }
    Ok(())
}

fn join<T>(handle: JoinHandle<Result<T, ProcessError>>) -> Result<T, ProcessError> {
    handle.join().map_err(|_| ProcessError::ThreadPanicked)?
}

#[cfg(all(test, unix))]
mod tests {
    use std::{env, ffi::OsString, fs, os::unix::fs::PermissionsExt, path::Path};

    use super::*;

    fn stub(root: &Path, script: &str) -> Spec {
        stub_with_startup_delay(root, script, 0)
    }

    fn stub_with_startup_delay(root: &Path, script: &str, startup_delay_secs: u64) -> Spec {
        let cwd = root.canonicalize().unwrap();
        let bin = cwd.join("test-tool");
        let delay = if startup_delay_secs == 0 {
            String::new()
        } else {
            format!("/bin/sleep {startup_delay_secs}\n")
        };
        fs::write(
            &bin,
            format!("#!/bin/sh\nprintf '%s\\n' \"$$\" > group.pid\n{delay}{script}\n"),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        // A newly written executable can take seconds to start under load on
        // macOS, so the shell reads the script instead of the kernel executing it.
        Spec {
            program: "/bin/sh".into(),
            args: vec![bin.into()],
            cwd,
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            env_remove: vec![],
        }
    }

    const LIMITS: Limits = Limits {
        stdout: 64 * 1024 * 1024,
        stderr: 1024 * 1024,
    };
    const SUCCESS_TIMEOUT: Duration = Duration::from_secs(30);
    const BACKGROUND_LIFETIME_SECS: u64 = 60;

    const QUEUED_BYTES: usize = 1536 * 1024;

    fn drain_stopped_socket(limit: u64) -> Result<Vec<u8>, ProcessError> {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let buffer_size: libc::c_int = 4 * 1024 * 1024;
        for (socket, option) in [(&writer, libc::SO_SNDBUF), (&reader, libc::SO_RCVBUF)] {
            let result = unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const buffer_size).cast(),
                    size_of_val(&buffer_size) as libc::socklen_t,
                )
            };
            assert_eq!(
                result,
                0,
                "could not raise socket buffer (option {option}): {}",
                io::Error::last_os_error()
            );
        }
        writer.set_nonblocking(true).unwrap();
        writer
            .write_all(&vec![b'a'; QUEUED_BYTES])
            .unwrap_or_else(|error| panic!("could not queue {QUEUED_BYTES} socket bytes: {error}"));

        let (wake, stop) = UnixStream::pair().unwrap();
        drop(WakeOnDrop(wake));
        let (overflow, _rx) = mpsc::channel();
        drain(reader, limit, Stream::Stdout, overflow, &stop)
    }

    #[test]
    fn stopped_drain_reads_all_queued_output() {
        let output = drain_stopped_socket(2 * 1024 * 1024).unwrap();
        assert_eq!(output.len(), QUEUED_BYTES);
        assert!(output.iter().all(|&byte| byte == b'a'));
    }

    #[test]
    fn stopped_drain_rejects_queued_output_over_limit() {
        let result = drain_stopped_socket(1280 * 1024);
        assert!(
            matches!(result, Err(ProcessError::OutputLimit(Stream::Stdout))),
            "expected OutputLimit, got {} bytes",
            result.as_ref().map_or(0, Vec::len)
        );
    }

    fn run(tool: &Spec, stdin: &[u8], timeout: Duration) -> Result<Collected, ProcessError> {
        let result = collect(tool, stdin, timeout, LIMITS, Termination::Immediate);
        assert_group_gone(&tool.cwd);
        result
    }

    #[test]
    fn large_input_and_output_do_not_deadlock() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            "/usr/bin/head -c 1048576 /dev/zero >&2\n/bin/cat",
        );
        let input = vec![b'a'; 4 * 1024 * 1024];
        let output = run(&tool, &input, SUCCESS_TIMEOUT).unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, input);
        assert_eq!(output.stderr, vec![0; LIMITS.stderr as usize]);
    }

    fn read_pid(root: &Path, marker: &str) -> Option<libc::pid_t> {
        // A concurrent read must not accept a partially written PID.
        fs::read_to_string(root.join(marker))
            .ok()?
            .strip_suffix('\n')?
            .parse::<libc::pid_t>()
            .ok()
            .filter(|&pid| pid > 0)
    }

    fn child_pid(root: &Path) -> Option<ProcessGuard> {
        read_pid(root, "child.pid").map(|pid| ProcessGuard(Some(pid)))
    }

    fn wait_for_child_pid<T>(
        root: &Path,
        job: &thread::ScopedJoinHandle<'_, T>,
    ) -> Option<ProcessGuard> {
        loop {
            if job.is_finished() {
                return child_pid(root);
            }
            if let Some(pid) = child_pid(root) {
                return Some(pid);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_group_gone(root: &Path) {
        // The shell publishes its group before it can spawn any fixture children.
        if let Some(group) = read_pid(root, "group.pid") {
            // A negative PID addresses the entire process group.
            let mut group = ProcessGuard(Some(-group));
            assert!(group.gone(), "process group survived");
        }
    }

    fn assert_descendant_gone(root: &Path, result: &Result<Collected, ProcessError>) {
        let pid = child_pid(root);
        assert_group_gone(root);
        let mut pid =
            pid.unwrap_or_else(|| panic!("test tool did not publish a descendant PID: {result:?}"));
        assert!(pid.gone(), "process group descendant survived");
    }

    struct ProcessGuard(Option<libc::pid_t>);

    impl ProcessGuard {
        fn gone(&mut self) -> bool {
            let pid = self.0.unwrap();
            let started = Instant::now();
            while started.elapsed() < SUCCESS_TIMEOUT {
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

    impl Drop for ProcessGuard {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }

    fn assert_oversized_output_fails(script: &str, stream: Stream) {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            &format!(
                "/bin/sleep {BACKGROUND_LIFETIME_SECS} &\nprintf '%s\\n' \"$!\" > child.pid\n{script}\nwait"
            ),
        );
        let limits = Limits {
            stdout: 32,
            stderr: 64,
        };
        let result = collect(&tool, &[], SUCCESS_TIMEOUT, limits, Termination::Immediate);
        assert_descendant_gone(dir.path(), &result);
        let Err(error) = result else {
            panic!("accepted oversized {stream}");
        };
        assert!(
            matches!(&error, ProcessError::OutputLimit(actual) if *actual == stream),
            "expected a failure for excessive {stream}, got {error:?}"
        );
    }

    #[test]
    fn oversized_stdout_kills_the_process_group() {
        assert_oversized_output_fails("/usr/bin/head -c 33 /dev/zero", Stream::Stdout);
    }

    #[test]
    fn oversized_stderr_kills_the_process_group() {
        assert_oversized_output_fails("/usr/bin/head -c 65 /dev/zero >&2", Stream::Stderr);
    }

    #[test]
    fn timeout_kills_the_whole_process_group() {
        assert_timeout_kills_the_whole_process_group(0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn timeout_kills_the_leader_after_it_changes_groups() {
        let dir = tempfile::tempdir().unwrap();
        let token = format!(
            "tempest-collect-regroup-{}",
            dir.path().file_name().unwrap().to_str().unwrap()
        );
        let _cleanup = DetachedHolderCleanup(token.clone());
        let tool = Spec {
            program: "/usr/bin/python3".into(),
            args: vec![
                "-c".into(),
                concat!(
                    "import os, pathlib, time\n",
                    "os.setpgid(0, os.getpgid(os.getppid()))\n",
                    "pathlib.Path('child.pid').write_text(f'{os.getpid()}\\n')\n",
                    "time.sleep(30)\n",
                )
                .into(),
                token.into(),
            ],
            cwd: dir.path().to_owned(),
            env: vec![],
            env_remove: vec![],
        };
        let timeout = Duration::from_secs(8);
        let started = Instant::now();
        let result = collect(&tool, &[], timeout, LIMITS, Termination::Immediate);
        let elapsed = started.elapsed();
        let pid = read_pid(dir.path(), "child.pid")
            .unwrap_or_else(|| panic!("leader never joined the other group: {result:?}"));
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "leader survived");
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        assert!(matches!(result, Err(ProcessError::TimedOut)), "{result:?}");
        assert!(
            elapsed < Duration::from_secs(15),
            "collect returned after {elapsed:?} with a {timeout:?} deadline"
        );
    }

    fn assert_timeout_kills_the_whole_process_group(startup_delay_secs: u64) {
        let (_, elapsed) = collect_until_started_and_timed_out(
            &format!(
                "/bin/sleep {BACKGROUND_LIFETIME_SECS} &\nprintf '%s\\n' \"$!\" > child.pid\nwait"
            ),
            startup_delay_secs,
            &[],
            Termination::Immediate,
        );
        assert!(elapsed < Duration::from_secs(BACKGROUND_LIFETIME_SECS / 2));
    }

    fn collect_until_started_and_timed_out(
        script: &str,
        startup_delay_secs: u64,
        stdin: &[u8],
        termination: Termination,
    ) -> (tempfile::TempDir, Duration) {
        const ATTEMPTS: usize = 4;
        let mut timeout = Duration::from_secs(2);
        let mut attempt = 1;
        loop {
            let dir = tempfile::tempdir().unwrap();
            let tool = stub_with_startup_delay(dir.path(), script, startup_delay_secs);
            let started = Instant::now();
            let (pid, result) = thread::scope(|scope| {
                let job = scope.spawn(|| collect(&tool, stdin, timeout, LIMITS, termination));
                let pid = wait_for_child_pid(dir.path(), &job);
                (pid, job.join())
            });
            let elapsed = started.elapsed();
            assert_group_gone(dir.path());
            let published_pid = pid.is_some();
            if let Some(mut pid) = pid {
                assert!(pid.gone(), "process group child survived");
            }
            let result = result.unwrap();
            assert!(
                matches!(result, Err(ProcessError::TimedOut)),
                "expected TimedOut, got {result:?}"
            );
            if published_pid && !dir.path().join("early-term").exists() {
                return (dir, elapsed);
            }
            // An attempt that timed out before the fixture was ready proves nothing.
            assert!(
                attempt < ATTEMPTS,
                "test tool was not ready at the deadline after {ATTEMPTS} attempts: {result:?}"
            );
            attempt += 1;
            timeout *= 2;
        }
    }

    #[test]
    fn exited_leader_with_a_background_child_returns() {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub(
            dir.path(),
            &format!(
                "/bin/sleep {BACKGROUND_LIFETIME_SECS} &\nprintf '%s\\n' \"$!\" > child.pid\nexit 0"
            ),
        );
        let started = Instant::now();
        let result = collect(&tool, &[], SUCCESS_TIMEOUT, LIMITS, Termination::Immediate);
        let elapsed = started.elapsed();
        assert_descendant_gone(dir.path(), &result);
        assert_eq!(result.unwrap().code, Some(0));
        assert!(elapsed < Duration::from_secs(BACKGROUND_LIFETIME_SECS / 2));
    }

    #[test]
    fn nonzero_exit_keeps_the_code_and_stderr() {
        assert_nonzero_exit_keeps_the_code_and_stderr(0);
    }

    fn assert_nonzero_exit_keeps_the_code_and_stderr(startup_delay_secs: u64) {
        let dir = tempfile::tempdir().unwrap();
        let tool = stub_with_startup_delay(
            dir.path(),
            "printf 'reason\\n' >&2\nexit 7",
            startup_delay_secs,
        );
        let output = run(&tool, &[], SUCCESS_TIMEOUT).unwrap();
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
        let path = "/some/path:/usr/bin:/bin";
        tool.env[0].1 = path.into();
        let output = run(&tool, &[], SUCCESS_TIMEOUT).unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{}\n{}\n", tool.cwd.display(), path)
        );
    }

    #[test]
    fn stub_that_never_reads_stdin_does_not_hang_the_writer() {
        const LIFETIME_SECS: u64 = 30;
        let (_, elapsed) = collect_until_started_and_timed_out(
            &format!("printf '%s\\n' \"$$\" > child.pid\nexec /bin/sleep {LIFETIME_SECS}"),
            0,
            &vec![0; 4 * 1024 * 1024],
            Termination::Immediate,
        );
        assert!(elapsed < Duration::from_secs(LIFETIME_SECS * 2 / 3));
    }

    #[test]
    fn missing_binary_is_a_failed_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let mut tool = stub(dir.path(), "exit 0");
        tool.program = dir.path().join("missing");
        let result = run(&tool, &[], Duration::from_secs(2));
        assert!(
            matches!(result, Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound)
        );
    }

    #[test]
    fn removed_variable_is_absent_from_the_child_environment() {
        let dir = tempfile::tempdir().unwrap();
        let mut spec = stub(dir.path(), "exit 0");
        spec.program = "/usr/bin/env".into();
        spec.args.clear();
        spec.env.clear();
        assert!(env::var_os("PATH").is_some());
        let inherited = run(&spec, &[], SUCCESS_TIMEOUT).unwrap();
        assert!(
            inherited
                .stdout
                .split(|&b| b == b'\n')
                .any(|line| line.starts_with(b"PATH="))
        );

        spec.env_remove.push(OsString::from("PATH"));
        let scrubbed = run(&spec, &[], SUCCESS_TIMEOUT).unwrap();
        assert!(
            !scrubbed
                .stdout
                .split(|&b| b == b'\n')
                .any(|line| line.starts_with(b"PATH="))
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a variable cannot be set and removed")]
    fn conflicting_environment_entries_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut spec = stub(dir.path(), "exit 0");
        spec.env_remove.push("PATH".into());
        let _ = run(&spec, &[], Duration::from_secs(2));
    }

    #[test]
    fn graceful_timeout_allows_cleanup_then_kills_a_term_ignoring_descendant() {
        let (dir, _) = collect_until_started_and_timed_out(
            r#"trap '
    if [ -s child.pid ] && read -r pid < child.pid; then
        printf cleaned > cleanup
    else
        : > early-term
    fi
    exit 0
' TERM
/bin/sh -c 'trap "" TERM; printf "%s\n" "$$" > child.pid; exec /bin/sleep 60' &
wait"#,
            0,
            &[],
            Termination::Graceful,
        );
        assert_eq!(fs::read(dir.path().join("cleanup")).unwrap(), b"cleaned");
    }

    #[test]
    fn delayed_startup_preserves_success_and_timeout_checks() {
        assert_nonzero_exit_keeps_the_code_and_stderr(3);
        assert_timeout_kills_the_whole_process_group(3);
    }

    struct DetachedHolderCleanup(String);

    impl Drop for DetachedHolderCleanup {
        fn drop(&mut self) {
            let started = Instant::now();
            loop {
                let output = std::process::Command::new("/bin/ps")
                    .args(["-axww", "-o", "pid=", "-o", "command="])
                    .output()
                    .expect("list detached holder processes");
                assert!(output.status.success(), "ps failed: {:?}", output.status);
                let commands = String::from_utf8_lossy(&output.stdout);
                let pids: Vec<libc::pid_t> = commands
                    .lines()
                    .filter_map(|line| {
                        let (pid, command) = line.trim_start().split_once(char::is_whitespace)?;
                        (command.split_ascii_whitespace().last() == Some(self.0.as_str()))
                            .then(|| pid.parse().expect("process PID"))
                    })
                    .collect();
                if pids.is_empty() {
                    return;
                }
                for &pid in &pids {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                assert!(
                    started.elapsed() < SUCCESS_TIMEOUT,
                    "detached holder processes survived: {pids:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Runs a tool that starts a sleeper in its own session, outside the
    /// process group that `collect` kills, with `streams` naming the standard
    /// streams the sleeper inherits from the tool.
    fn collect_with_detached_holder(
        streams: &str,
        stdin: &[u8],
        script: &str,
    ) -> (Result<Collected, ProcessError>, Duration) {
        let dir = tempfile::tempdir().unwrap();
        // Both processes carry this token even before the launcher publishes child.pid.
        let token = format!(
            "tempest-collect-holder-{}",
            dir.path().file_name().unwrap().to_str().unwrap()
        );
        let cleanup = DetachedHolderCleanup(token.clone());
        let tool = stub(
            dir.path(),
            &format!(
                r#"python3 -c 'import pathlib, subprocess, sys; child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep({BACKGROUND_LIFETIME_SECS})", sys.argv[1]], start_new_session=True, {streams}); pathlib.Path("child.pid").write_text("%d\n" % child.pid)' '{token}'
{script}"#
            ),
        );
        let started = Instant::now();
        let result = collect(
            &tool,
            stdin,
            SUCCESS_TIMEOUT,
            LIMITS,
            Termination::Immediate,
        );
        let elapsed = started.elapsed();
        let pid = read_pid(dir.path(), "child.pid")
            .unwrap_or_else(|| panic!("test tool did not publish the detached PID: {result:?}"));
        let held = unsafe { libc::kill(pid, 0) } == 0;
        drop(cleanup);
        assert_group_gone(dir.path());
        assert!(held, "detached holder exited before collect returned");
        (result, elapsed)
    }

    #[test]
    fn exited_leader_returns_while_a_detached_process_holds_the_output_pipes() {
        let (result, elapsed) = collect_with_detached_holder(
            "stdin=subprocess.DEVNULL",
            &[],
            "printf out\nprintf err >&2\nexit 7",
        );
        let output = result.unwrap();
        assert_eq!(output.code, Some(7));
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
        assert!(elapsed < Duration::from_secs(BACKGROUND_LIFETIME_SECS / 2));
    }

    #[test]
    fn exited_leader_returns_while_a_detached_process_holds_stdin() {
        let (result, elapsed) = collect_with_detached_holder(
            "stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL",
            &vec![0; 4 * 1024 * 1024],
            "exit 0",
        );
        let output = result.unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, b"");
        assert_eq!(output.stderr, b"");
        assert!(elapsed < Duration::from_secs(BACKGROUND_LIFETIME_SECS / 2));
    }
}
