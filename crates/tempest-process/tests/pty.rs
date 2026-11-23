#![cfg(unix)]

#[path = "pty/stream.rs"]
mod stream;

use std::{
    fs, io,
    path::Path,
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, Spec,
    pty::{Event, Session, Size, spawn},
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

struct ProcessGuard(libc::pid_t);

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        unsafe { libc::kill(self.0, libc::SIGKILL) };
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
    let background = ProcessGuard(
        fs::read_to_string(dir.path().join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap(),
    );
    session.write(b"exit\n").unwrap();
    assert_eq!(
        finish(&session, Duration::from_secs(2)).1,
        ExitStatus::Code(0)
    );
    assert_eq!(
        unsafe { libc::kill(background.0, 0) },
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
