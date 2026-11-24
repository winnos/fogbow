#![cfg(unix)]

use std::{
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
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
        Self(Some(read_pid(dir, "child.pid")))
    }

    fn assert_gone(&mut self) {
        assert_gone(self.0.unwrap());
        self.0 = None;
    }
}

impl Drop for Descendant {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn read_pid(dir: &Path, file: &str) -> libc::pid_t {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(pid) = fs::read_to_string(dir.join(file))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .filter(|&pid| pid > 1)
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "process did not publish {file}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_gone(pid: libc::pid_t) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return;
        }
        assert!(Instant::now() < deadline, "process {pid} survived");
        thread::sleep(Duration::from_millis(10));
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

struct ProcessGroup(Option<libc::pid_t>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(leader) = self.0 {
            // The fixture is spawned as the leader of its own process group.
            unsafe { libc::kill(-leader, libc::SIGKILL) };
        }
    }
}

fn backpressured_group(dir: &Path) -> (Running, ProcessGroup) {
    let running = spawn(&shell(
        dir,
        "echo $$ > leader.pid; while [ ! -f proceed ]; do sleep 0.01; done; trap '' TERM; sleep 60 & echo $! > child.pid; exec head -c 16777216 /dev/zero",
    ))
    .unwrap();
    let group = ProcessGroup(Some(read_pid(dir, "leader.pid")));
    // Install cleanup before the leader starts ignoring TERM.
    fs::write(dir.join("proceed"), b"").unwrap();
    (running, group)
}

#[test]
fn drop_does_not_wait_for_the_grace_or_a_reader_and_cleans_up_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let (running, mut group) = backpressured_group(dir.path());
    let mut child = Descendant::read(dir.path());
    assert!(matches!(next(&running), Event::Stdout(_)));
    let started = Instant::now();
    drop(running);
    assert!(started.elapsed() < Duration::from_millis(100));
    child.assert_gone();
    assert_gone(-group.0.unwrap());
    group.0 = None;
}

#[test]
fn backpressured_group_is_killed_on_unwind() {
    let dir = tempfile::tempdir().unwrap();
    let (running, group) = backpressured_group(dir.path());
    let leader = group.0.unwrap();
    let mut child = Descendant::read(dir.path());
    assert!(matches!(next(&running), Event::Stdout(_)));
    let result = std::panic::catch_unwind(move || {
        let _group = group;
        panic!("simulated test assertion failure");
    });
    assert!(result.is_err());
    // Keep Running alive to require cleanup from the unwind itself.
    assert_gone(-leader);
    child.assert_gone();
    assert_eq!(exit(&running).2, ExitStatus::Signal(libc::SIGKILL));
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

#[test]
fn stream_child_does_not_inherit_a_stray_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let mut pipe = [-1; 2];
    let pipe = unsafe {
        assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
        pipe.map(|fd| OwnedFd::from_raw_fd(fd))
    };
    for fd in &pipe {
        assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) }, 0);
    }
    let mut spec = shell(dir.path(), "");
    spec.program = "/bin/ls".into();
    spec.args = vec!["/dev/fd".into()];
    let (stdout, stderr, status) = exit(&spawn(&spec).unwrap());
    assert_eq!(status, ExitStatus::Code(0), "{stderr:?}");
    // Darwin ls also opens the working directory while traversing /dev/fd.
    let expected: &[&str] = if cfg!(target_os = "macos") {
        &["0", "1", "2", "3", "4"]
    } else {
        &["0", "1", "2", "3"]
    };
    let stdout = String::from_utf8(stdout).unwrap();
    assert_eq!(stdout.split_whitespace().collect::<Vec<_>>(), expected);
    drop(pipe);
}
