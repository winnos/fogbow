#![cfg(unix)]

use std::{
    fs, io,
    path::Path,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Event, ExitStatus, ProcessError, Running, Spec, spawn};

fn shell(dir: &Path, script: &str) -> Spec {
    Spec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: dir.to_owned(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        env_remove: vec![],
    }
}

fn next(running: &Running) -> Event {
    running
        .events()
        .recv_timeout(Duration::from_secs(5))
        .expect("expected a process event")
}

fn exit(running: &Running) -> (Vec<u8>, Vec<u8>, ExitStatus) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    loop {
        match next(running) {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => {
                assert!(matches!(
                    running.events().recv_timeout(Duration::from_secs(1)),
                    Err(RecvTimeoutError::Disconnected)
                ));
                return (stdout, stderr, status);
            }
        }
    }
}

struct Descendant(Option<libc::pid_t>);

impl Descendant {
    fn read(dir: &Path) -> Self {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(pid) = fs::read_to_string(dir.join("child.pid"))
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .filter(|&pid| pid > 0)
            {
                return Self(Some(pid));
            }
            assert!(Instant::now() < deadline, "child did not publish its PID");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_gone(&mut self) {
        let pid = self.0.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if unsafe { libc::kill(pid, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                self.0 = None;
                return;
            }
            assert!(Instant::now() < deadline, "descendant {pid} survived");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Descendant {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

#[test]
fn streams_both_pipes_before_reporting_exit() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(
        dir.path(),
        "if read -r line; then exit 99; fi; printf out; printf err >&2; exit 7",
    ))
    .unwrap();
    assert_eq!(
        exit(&running),
        (b"out".to_vec(), b"err".to_vec(), ExitStatus::Code(7))
    );
}

#[test]
fn delivers_output_while_the_leader_is_still_running() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(
        dir.path(),
        "printf ready; while [ ! -f proceed ]; do sleep 0.01; done",
    ))
    .unwrap();
    let mut output = Vec::new();
    while output.len() < b"ready".len() {
        let Event::Stdout(bytes) = next(&running) else {
            panic!("expected stdout before exit");
        };
        output.extend(bytes);
    }
    assert_eq!(output, b"ready");
    fs::write(dir.path().join("proceed"), b"").unwrap();
    assert_eq!(exit(&running).2, ExitStatus::Code(0));
}

#[test]
fn cleans_up_a_descendant_holding_the_pipes_after_leader_exit() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(dir.path(), "sleep 60 & echo $! > child.pid")).unwrap();
    let mut child = Descendant::read(dir.path());
    assert_eq!(exit(&running).2, ExitStatus::Code(0));
    child.assert_gone();
}

#[test]
fn reports_exit_while_a_detached_child_holds_both_output_pipes() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(
        dir.path(),
        r#"python3 -c 'import pathlib, subprocess; child = subprocess.Popen(["/bin/sleep", "60"], start_new_session=True); pathlib.Path("child.pid").write_text(str(child.pid))'; printf out; printf err >&2; exit 7"#,
    ))
    .unwrap();
    let child = Descendant::read(dir.path());
    assert_eq!(
        exit(&running),
        (b"out".to_vec(), b"err".to_vec(), ExitStatus::Code(7))
    );
    assert_eq!(unsafe { libc::kill(child.0.unwrap(), 0) }, 0);
}

#[test]
fn cloned_killer_signals_the_group_once_and_stops_signaling_after_exit() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(dir.path(), "sleep 60 & echo $! > child.pid; wait")).unwrap();
    let mut child = Descendant::read(dir.path());
    let killer = running.killer();
    let clone = killer.clone();
    assert!(thread::spawn(move || clone.kill()).join().unwrap());
    assert_eq!(exit(&running).2, ExitStatus::Signal(libc::SIGTERM));
    assert!(!killer.kill());
    child.assert_gone();
}

#[test]
fn a_term_ignoring_leader_is_killed_after_the_grace() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(dir.path(), "trap '' TERM; printf x; exec sleep 60")).unwrap();
    assert!(matches!(next(&running), Event::Stdout(bytes) if bytes == b"x"));
    let killer = running.killer();
    let started = Instant::now();
    assert!(killer.kill());
    assert!(!killer.kill());
    assert_eq!(exit(&running).2, ExitStatus::Signal(libc::SIGKILL));
    assert!(started.elapsed() >= Duration::from_secs(2));
}

#[test]
fn drop_does_not_wait_for_the_grace_or_a_reader_and_cleans_up_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let running = spawn(&shell(
        dir.path(),
        "trap '' TERM; sleep 60 & echo $! > child.pid; exec yes",
    ))
    .unwrap();
    let mut child = Descendant::read(dir.path());
    let started = Instant::now();
    drop(running);
    assert!(started.elapsed() < Duration::from_millis(100));
    child.assert_gone();
}

#[test]
fn missing_executable_reports_a_spawn_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = shell(dir.path(), "");
    spec.program = dir.path().join("missing");
    assert!(
        matches!(spawn(&spec), Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound)
    );
}
