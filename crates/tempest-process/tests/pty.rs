#![cfg(unix)]

#[path = "pty/stream.rs"]
mod stream;

use std::{
    fs, io,
    path::Path,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, Spec,
    pty::{Event, Handle, Session, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };

fn shell(dir: &Path, args: &[&str]) -> Spec {
    Spec {
        program: "/bin/sh".into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd: dir.to_owned(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        env_remove: vec!["ENV".into()],
    }
}

fn run(dir: &Path, script: &str) -> Session {
    spawn(&shell(dir, &["-c", script]), SIZE).unwrap()
}

fn next(session: &Session, deadline: Instant) -> Event {
    session
        .events()
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("expected a terminal event")
}

fn finish(session: &Session, timeout: Duration) -> (Vec<u8>, ExitStatus) {
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    loop {
        match next(session, deadline) {
            Event::Output(data) => output.extend(data),
            Event::Exited(status) => {
                assert!(matches!(
                    session.events().recv_timeout(Duration::from_secs(1)),
                    Err(RecvTimeoutError::Disconnected)
                ));
                return (output, status);
            }
        }
    }
}

fn output_until(session: &Session, needle: &[u8]) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = Vec::new();
    while !output.windows(needle.len()).any(|window| window == needle) {
        match next(session, deadline) {
            Event::Output(data) => output.extend(data),
            Event::Exited(status) => panic!("exited with {status:?}, output {output:?}"),
        }
    }
    output
}

struct ProcessGuard(Option<libc::pid_t>);

impl ProcessGuard {
    fn read(path: &Path) -> Self {
        let pid = fs::read_to_string(path).unwrap().trim().parse().unwrap();
        assert!(pid > 0);
        Self(Some(pid))
    }

    fn pid(&self) -> libc::pid_t {
        self.0.unwrap()
    }

    fn assert_gone(mut self) {
        let pid = self.pid();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if unsafe { libc::kill(pid, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                self.0 = None;
                return;
            }
            assert!(Instant::now() < deadline, "process {pid} survived teardown");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

#[test]
fn delivers_output_before_wait_status() {
    let dir = tempfile::tempdir().unwrap();
    let timeout = Duration::from_secs(5);
    assert_eq!(
        finish(&run(dir.path(), "printf hello"), timeout),
        (b"hello".to_vec(), ExitStatus::Code(0))
    );
    assert_eq!(
        finish(&run(dir.path(), "printf failure >&2; exit 7"), timeout),
        (b"failure".to_vec(), ExitStatus::Code(7))
    );
    assert_eq!(
        finish(&run(dir.path(), "kill -KILL $$"), timeout).1,
        ExitStatus::Signal(libc::SIGKILL)
    );
}

#[test]
fn writes_to_the_shell_and_reads_its_response() {
    let dir = tempfile::tempdir().unwrap();
    let session = spawn(&shell(dir.path(), &[]), SIZE).unwrap();
    session.write(b"echo marker-$((6*7))\nexit\n").unwrap();
    let (output, status) = finish(&session, Duration::from_secs(5));
    assert!(String::from_utf8_lossy(&output).contains("marker-42\r\n"));
    assert_eq!(status, ExitStatus::Code(0));
}

#[test]
fn shell_has_a_controlling_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "tty; printf 'sid=%s\ntpgid=%s\n' \"$$\" \"$(ps -o tpgid= -p $$)\"",
    );
    let (output, status) = finish(&session, Duration::from_secs(5));
    assert_eq!(status, ExitStatus::Code(0));
    let output = String::from_utf8(output).unwrap();
    let mut lines = output.lines();
    let tty = lines.next().unwrap();
    assert!(
        tty.starts_with("/dev/ttys") || tty.starts_with("/dev/pts/"),
        "{tty}"
    );
    let sid = lines.next().unwrap().strip_prefix("sid=").unwrap();
    let tpgid = lines.next().unwrap().strip_prefix("tpgid=").unwrap().trim();
    assert_eq!(sid, tpgid, "{output}");
}

#[test]
fn reports_exit_while_a_hup_ignoring_background_job_remains_alive() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "(trap '' HUP; : > ready; exec sleep 60) & \
         while [ ! -f ready ]; do sleep 0.01; done; \
         printf '%s\n' \"$!\" > pid; printf ready; read -r line",
    );
    output_until(&session, b"ready");
    let background = ProcessGuard::read(&dir.path().join("pid"));
    session.write(b"exit\n").unwrap();
    assert_eq!(
        finish(&session, Duration::from_secs(2)).1,
        ExitStatus::Code(0)
    );
    assert_eq!(
        unsafe { libc::kill(background.pid(), 0) },
        0,
        "{}",
        io::Error::last_os_error()
    );
}

#[test]
fn queues_a_large_write_while_the_child_is_not_reading() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "stty raw && printf ready && sleep 1 && head -c 65536 > out",
    );
    output_until(&session, b"ready");
    let bytes: Vec<_> = (0..65536).map(|n| (n % 251) as u8).collect();
    let started = Instant::now();
    session.write(&bytes).unwrap();
    assert!(started.elapsed() < Duration::from_millis(100));
    assert_eq!(
        finish(&session, Duration::from_secs(5)).1,
        ExitStatus::Code(0)
    );
    assert_eq!(fs::read(dir.path().join("out")).unwrap(), bytes);
}

#[test]
fn input_backpressure_keeps_kill_prompt_when_the_child_never_reads() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(dir.path(), "stty raw; printf ready; exec sleep 60");
    output_until(&session, b"ready");
    let chunk = vec![b'x'; 64 * 1024];
    let results: Vec<_> = (0..128).map(|_| session.write(&chunk)).collect();
    assert!(results.iter().any(|result| {
        result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
    }));
    assert_eq!(
        session
            .write(&[chunk.as_slice(), b"x"].concat())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let started = Instant::now();
    session.kill();
    assert!(started.elapsed() < Duration::from_millis(100));
    finish(&session, Duration::from_secs(5));
}

#[test]
fn output_backpressure_stops_an_undrained_child_and_drop_is_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "printf ready; head -c 4194304 /dev/zero; : > completed; exec sleep 60",
    );
    output_until(&session, b"ready");
    let completed = dir.path().join("completed");
    let deadline = Instant::now() + Duration::from_secs(1);
    while !completed.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !completed.exists(),
        "child finished writing with no output consumer"
    );
    let started = Instant::now();
    drop(session);
    assert!(started.elapsed() < Duration::from_millis(100));
}

#[test]
fn reports_initial_size_and_updates_the_slave_on_resize() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(dir.path(), "stty size; read -r line; stty size");
    output_until(&session, b"24 80\r\n");
    let resized = Size {
        rows: 40,
        cols: 100,
    };
    session.resize(resized).unwrap();
    session.write(b"go\n").unwrap();
    let (output, status) = finish(&session, Duration::from_secs(5));
    assert!(output.ends_with(b"40 100\r\n"), "{output:?}");
    assert_eq!(status, ExitStatus::Code(0));
    session.kill();
    assert_eq!(
        session.resize(resized).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

fn interactive_shell(dir: &Path) -> Session {
    let mut spec = shell(dir, &["--noprofile", "--norc", "-i"]);
    spec.program = "/bin/bash".into();
    spec.env.extend([
        ("HOME".into(), dir.as_os_str().into()),
        ("TERM".into(), "dumb".into()),
        ("PS1".into(), "pty-test> ".into()),
        ("INPUTRC".into(), "/dev/null".into()),
    ]);
    spec.env_remove
        .extend(["BASH_ENV", "PROMPT_COMMAND", "SHELLOPTS", "BASHOPTS"].map(Into::into));
    let session = spawn(&spec, SIZE).unwrap();
    output_until(&session, b"pty-test> ");
    session
}

fn foreground_job(dir: &Path, ignore_hup: bool) -> (Session, ProcessGuard, ProcessGuard) {
    let session = interactive_shell(dir);
    let trap = if ignore_hup { "trap '' HUP\n" } else { "" };
    fs::write(
        dir.join("job.sh"),
        format!("{trap}printf '%s\\n' \"$$\" > fg.pid\nprintf 'job-ready\\n'\nexec sleep 300\n"),
    )
    .unwrap();
    session
        .write(b"printf '%s\\n' \"$$\" > shell.pid; sh job.sh\n")
        .unwrap();
    output_until(&session, b"\r\njob-ready\r\n");
    let shell = ProcessGuard::read(&dir.join("shell.pid"));
    let foreground = ProcessGuard::read(&dir.join("fg.pid"));
    assert_eq!(unsafe { libc::getpgid(foreground.pid()) }, foreground.pid());
    assert_ne!(foreground.pid(), shell.pid());
    (session, shell, foreground)
}

#[test]
fn kill_hangs_up_a_foreground_job_in_its_own_group() {
    let dir = tempfile::tempdir().unwrap();
    let (session, shell, foreground) = foreground_job(dir.path(), false);
    session.kill();
    assert_eq!(
        session.write(b"exit\n").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(
        session.resize(SIZE).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    finish(&session, Duration::from_secs(5));
    shell.assert_gone();
    foreground.assert_gone();
}

#[test]
fn kill_escalates_for_a_foreground_group_ignoring_hangup() {
    let dir = tempfile::tempdir().unwrap();
    let (session, shell, foreground) = foreground_job(dir.path(), true);
    let started = Instant::now();
    session.kill();
    assert_eq!(unsafe { libc::kill(foreground.pid(), 0) }, 0);
    finish(&session, Duration::from_secs(5));
    assert!(started.elapsed() >= Duration::from_secs(2));
    shell.assert_gone();
    foreground.assert_gone();
}

#[test]
fn kills_a_foreground_pipeline_after_its_group_leader_is_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let session = interactive_shell(dir.path());
    fs::write(
        dir.path().join("first.sh"),
        "echo $$ > leader.pid; : > leader-ready; while [ ! -f leave ]; do sleep 0.01; done",
    )
    .unwrap();
    fs::write(
        dir.path().join("last.sh"),
        "trap '' HUP; echo $$ > member.pid; while [ ! -f leader-ready ]; do sleep 0.01; done; printf 'pipeline-ready\n'; exec sleep 60",
    )
    .unwrap();
    session.write(b"sh first.sh | sh last.sh\n").unwrap();
    output_until(&session, b"\r\npipeline-ready\r\n");
    let leader = ProcessGuard::read(&dir.path().join("leader.pid"));
    let member = ProcessGuard::read(&dir.path().join("member.pid"));
    assert_eq!(unsafe { libc::getpgid(member.pid()) }, leader.pid());
    fs::write(dir.path().join("leave"), []).unwrap();
    leader.assert_gone();
    session.kill();
    finish(&session, Duration::from_secs(5));
    member.assert_gone();
}

#[test]
fn drop_returns_promptly_and_removes_the_shell() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "trap '' HUP; printf '%s\\n' \"$$\" > shell.pid; printf ready; exec sleep 300",
    );
    output_until(&session, b"ready");
    let shell = ProcessGuard::read(&dir.path().join("shell.pid"));
    let started = Instant::now();
    drop(session);
    assert!(started.elapsed() < Duration::from_millis(100));
    shell.assert_gone();
}

#[test]
fn a_handle_writes_and_resizes_from_another_thread() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "echo $$ > shell.pid; stty size; read -r line; stty size; printf 'received=%s\\n' \"$line\"",
    );
    output_until(&session, b"24 80\r\n");
    let shell = ProcessGuard::read(&dir.path().join("shell.pid"));
    let handle = session.handle();
    thread::spawn(move || {
        handle
            .resize(Size {
                rows: 40,
                cols: 100,
            })
            .unwrap();
        handle.write(b"go\n").unwrap();
    })
    .join()
    .unwrap();
    let (output, status) = finish(&session, Duration::from_secs(5));
    shell.assert_gone();
    assert_eq!(status, ExitStatus::Code(0));
    assert!(output.ends_with(b"40 100\r\nreceived=go\r\n"), "{output:?}");
}

#[test]
fn a_handle_kill_from_another_thread_removes_the_shell_and_its_foreground_job() {
    let dir = tempfile::tempdir().unwrap();
    let (session, shell, foreground) = foreground_job(dir.path(), true);
    let handle = session.handle();
    thread::spawn(move || handle.kill()).join().unwrap();
    finish(&session, Duration::from_secs(5));
    shell.assert_gone();
    foreground.assert_gone();
}

#[test]
fn a_handle_reports_broken_pipe_after_teardown() {
    let dir = tempfile::tempdir().unwrap();
    let session = run(
        dir.path(),
        "echo $$ > shell.pid; printf ready; read -r line",
    );
    output_until(&session, b"ready");
    let shell = ProcessGuard::read(&dir.path().join("shell.pid"));
    drop(session.handle());
    let handle = session.handle();
    session.write(b"go\n").unwrap();
    assert_eq!(
        finish(&session, Duration::from_secs(5)).1,
        ExitStatus::Code(0)
    );
    shell.assert_gone();
    drop(session);
    assert_eq!(
        handle.write(b"exit\n").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(
        handle.resize(SIZE).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[test]
fn handle_is_send_and_sync() {
    fn assert_send_and_sync<T: Send + Sync>() {}
    assert_send_and_sync::<Handle>();
}
