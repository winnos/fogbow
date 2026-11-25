#![cfg(target_os = "macos")]
//! Session lifecycle on the macOS fork/exec path: repeated and concurrent
//! sessions must release every descriptor, kqueue, child and guard process.

use std::{
    fs, io,
    path::Path,
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard, mpsc::RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, ProcessError, Spec,
    pty::{Event, Session, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };
const KILL_GRACE: Duration = Duration::from_secs(2);

/// Every test here inspects process-wide state, so none may overlap.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|error| error.into_inner())
}

fn spec(dir: &Path, program: &str, args: &[&str]) -> Spec {
    Spec {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd: dir.to_owned(),
        env: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), dir.as_os_str().into()),
            ("TERM".into(), "dumb".into()),
            ("PS1".into(), "pty-test> ".into()),
            ("INPUTRC".into(), "/dev/null".into()),
        ],
        env_remove: ["ENV", "BASH_ENV", "PROMPT_COMMAND", "SHELLOPTS", "BASHOPTS"]
            .map(Into::into)
            .into(),
    }
}

/// Collect output until Exited, then require the channel to close.
fn finish(session: &Session, timeout: Duration) -> (Vec<u8>, ExitStatus) {
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(bytes)) => output.extend(bytes),
            Ok(Event::Exited(status)) => {
                assert!(matches!(
                    session.events().recv_timeout(Duration::from_secs(1)),
                    Err(RecvTimeoutError::Disconnected)
                ));
                return (output, status);
            }
            Err(error) => panic!("{error}: {}", String::from_utf8_lossy(&output)),
        }
    }
}

fn output_until(session: &Session, needle: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = Vec::new();
    while !output.windows(needle.len()).any(|window| window == needle) {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(bytes)) => output.extend(bytes),
            Ok(Event::Exited(status)) => panic!("exited with {status:?}: {output:?}"),
            Err(error) => panic!("{error}: {}", String::from_utf8_lossy(&output)),
        }
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> Result<(), String>) {
    let deadline = Instant::now() + timeout;
    loop {
        match done() {
            Ok(()) => return,
            Err(state) if Instant::now() >= deadline => panic!("{what}: {state}"),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn descriptors() -> usize {
    // read_dir holds one descriptor of its own, the same on every call.
    fs::read_dir("/dev/fd").unwrap().count()
}

fn lsof_self() -> String {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-n", "-P", "-p", &std::process::id().to_string()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn kqueues(lsof: &str) -> usize {
    lsof.lines()
        .filter(|line| line.split_whitespace().nth(4) == Some("KQUEUE"))
        .count()
}

/// Every process as `pid ppid stat comm`, without the listing's own ps.
fn processes() -> Vec<String> {
    let ps = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,stat=,comm="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let own = ps.id().to_string();
    let output = ps.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.split_whitespace().next() != Some(own.as_str()))
        .map(str::to_owned)
        .collect()
}

/// Guards and intermediate children are forks of this test binary that never
/// exec, so they keep its command name.
fn forks_of_this_binary() -> Vec<String> {
    let me = std::process::id().to_string();
    let all = processes();
    let field = |line: &String, index| line.split_whitespace().nth(index).map(str::to_owned);
    let name = all
        .iter()
        .find(|line| field(line, 0).as_deref() == Some(me.as_str()))
        .and_then(|line| field(line, 3))
        .expect("this process is listed");
    all.into_iter()
        .filter(|line| {
            field(line, 0).as_deref() != Some(me.as_str())
                && field(line, 3).as_deref() == Some(name.as_str())
        })
        .collect()
}

/// No child of this process remains, running or zombie. This lists rather
/// than waits: a wait would reap the shell the session keeps unreaped.
fn children() -> Result<(), String> {
    let me = std::process::id().to_string();
    let left = processes()
        .into_iter()
        .filter(|line| line.split_whitespace().nth(1) == Some(me.as_str()))
        .collect::<Vec<_>>();
    if left.is_empty() {
        Ok(())
    } else {
        Err(format!("{left:#?}"))
    }
}

fn assert_nothing_survives() {
    wait_until("children", Duration::from_secs(5), children);
    wait_until("guard survivors", Duration::from_secs(5), || {
        let left = forks_of_this_binary();
        if left.is_empty() {
            Ok(())
        } else {
            Err(format!("{left:#?}"))
        }
    });
}

fn gone(target: libc::pid_t) -> Result<(), String> {
    if unsafe { libc::kill(target, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    {
        Ok(())
    } else {
        Err(format!("process {target} survived"))
    }
}

fn read_pid(path: &Path) -> libc::pid_t {
    let mut pid = 0;
    wait_until("pid file", Duration::from_secs(10), || {
        pid = fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        if pid > 1 {
            Ok(())
        } else {
            Err(path.display().to_string())
        }
    });
    pid
}

#[derive(Default)]
struct ProcessCleanup {
    pid: Option<libc::pid_t>,
    group: Option<libc::pid_t>,
}

impl ProcessCleanup {
    fn arm(&mut self, pid: libc::pid_t) {
        self.pid = Some(pid);
        self.group = Some(-pid);
    }

    fn verify_gone(&mut self, what: &str, timeout: Duration) {
        for target in [&mut self.pid, &mut self.group] {
            let pid = target.unwrap();
            wait_until(what, timeout, || gone(pid));
            *target = None;
        }
    }
}

impl Drop for ProcessCleanup {
    fn drop(&mut self) {
        for target in [self.group, self.pid].into_iter().flatten() {
            if gone(target).is_err() {
                unsafe { libc::kill(target, libc::SIGKILL) };
            }
        }
    }
}

/// An interactive bash running a foreground job in its own group.
fn foreground_job(dir: &Path, ignore_hup: bool) -> (Session, ProcessCleanup, ProcessCleanup) {
    let _ = fs::remove_file(dir.join("shell.pid"));
    let _ = fs::remove_file(dir.join("fg.pid"));
    let mut shell = ProcessCleanup::default();
    let mut foreground = ProcessCleanup::default();
    let session = spawn(
        &spec(dir, "/bin/bash", &["--noprofile", "--norc", "-i"]),
        SIZE,
    )
    .unwrap();
    output_until(&session, b"pty-test> ");
    session
        .write(b"printf '%s\\n' \"$$\" > shell.pid\n")
        .unwrap();
    shell.arm(read_pid(&dir.join("shell.pid")));
    let trap = if ignore_hup { "trap \"\" HUP; " } else { "" };
    session
        .write(
            format!(
                "/bin/sh -c 'printf \"%s\\n\" \"$$\" > fg.pid; read -r line || exit; \
                 {trap}printf \"job-ready\\n\"; exec /bin/sleep 300'\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let pid = read_pid(&dir.join("fg.pid"));
    foreground.arm(pid);
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    // The job cannot ignore HUP or enter its long sleep until cleanup is armed.
    session.write(b"continue\n").unwrap();
    output_until(&session, b"\r\njob-ready\r\n");
    (session, shell, foreground)
}

/// One pass through every way a session ends.
fn every_ending(dir: &Path, with_job: bool) {
    let (output, status) = finish(
        &spawn(&spec(dir, "/bin/sh", &["-c", "printf done"]), SIZE).unwrap(),
        Duration::from_secs(5),
    );
    assert_eq!(
        (output.as_slice(), status),
        (&b"done"[..], ExitStatus::Code(0))
    );

    assert!(matches!(
        spawn(&spec(dir, "./missing", &[]), SIZE),
        Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    assert!(matches!(
        spawn(&spec(&dir.join("missing"), "/bin/sh", &[]), SIZE),
        Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound
    ));

    drop(spawn(&spec(dir, "/bin/sleep", &["300"]), SIZE).unwrap());

    let session = spawn(&spec(dir, "/bin/sleep", &["300"]), SIZE).unwrap();
    session.kill();
    session.kill();
    assert_eq!(
        finish(&session, Duration::from_secs(5)).1,
        ExitStatus::Signal(libc::SIGHUP)
    );

    if with_job {
        let (session, mut shell, mut foreground) = foreground_job(dir, false);
        session.kill();
        finish(&session, Duration::from_secs(5));
        shell.verify_gone("shell", Duration::from_secs(5));
        foreground.verify_gone("job", Duration::from_secs(5));
    }
}

#[test]
fn repeated_sessions_release_descriptors_kqueues_children_and_guards() {
    // Each round includes a kill, whose Exited waits out the 2 s grace.
    const ROUNDS: usize = 10;
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    every_ending(dir.path(), true);
    assert_nothing_survives();
    let fds = descriptors();
    let queues = kqueues(&lsof_self());
    // Each detector sees what it looks for.
    {
        let queue = unsafe { libc::kqueue() };
        assert!(queue >= 0);
        assert_eq!(descriptors(), fds + 1);
        assert_eq!(kqueues(&lsof_self()), queues + 1);
        unsafe { libc::close(queue) };
        let session = spawn(&spec(dir.path(), "/bin/sleep", &["300"]), SIZE).unwrap();
        assert!(children().is_err());
        assert!(!forks_of_this_binary().is_empty(), "no guard process seen");
        drop(session);
        assert_nothing_survives();
    }
    for round in 0..ROUNDS {
        every_ending(dir.path(), round % 3 == 0);
    }
    assert_nothing_survives();
    wait_until("descriptors", Duration::from_secs(5), || {
        let now = descriptors();
        let lsof = lsof_self();
        if now == fds && kqueues(&lsof) == queues {
            Ok(())
        } else {
            Err(format!(
                "{fds} descriptors and {queues} kqueues before, {now} and {} after:\n{lsof}",
                kqueues(&lsof)
            ))
        }
    });
    eprintln!(
        "PROBE leak check: {fds} descriptors, {queues} kqueues before and after {ROUNDS} rounds"
    );
}

#[test]
fn concurrent_spawns_each_report_their_own_output_and_status() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    thread::scope(|scope| {
        for thread in 0..8 {
            scope.spawn(move || {
                for round in 0..8 {
                    if round % 4 == 3 {
                        assert!(matches!(
                            spawn(&spec(dir, "./missing", &[]), SIZE),
                            Err(ProcessError::Spawn(error))
                                if error.kind() == io::ErrorKind::NotFound
                        ));
                        continue;
                    }
                    let code = thread * 10 + round;
                    let script = format!("printf token-{code}; exit {code}");
                    let session = spawn(&spec(dir, "/bin/sh", &["-c", &script]), SIZE).unwrap();
                    let (output, status) = finish(&session, Duration::from_secs(10));
                    assert_eq!(output, format!("token-{code}").into_bytes());
                    assert_eq!(status, ExitStatus::Code(code));
                }
            });
        }
    });
    assert_nothing_survives();
}

#[test]
fn exited_follows_every_byte_of_a_burst_written_just_before_exit() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    const BYTES: usize = 256 * 1024;
    for _ in 0..10 {
        let script = format!("head -c {BYTES} /dev/zero | tr '\\0' x; exit 4");
        let session = spawn(&spec(dir.path(), "/bin/sh", &["-c", &script]), SIZE).unwrap();
        let (output, status) = finish(&session, Duration::from_secs(10));
        assert_eq!(status, ExitStatus::Code(4));
        assert_eq!(output.len(), BYTES);
        assert!(output.iter().all(|&byte| byte == b'x'));
    }
    assert_nothing_survives();
}

#[test]
fn kill_racing_a_natural_exit_reports_exactly_one_exit() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| {
                let session = spawn(&spec(dir.path(), "/bin/sh", &["-c", "exit 3"]), SIZE).unwrap();
                let started = Instant::now();
                session.kill();
                assert!(started.elapsed() < Duration::from_millis(100));
                let (_, status) = finish(&session, Duration::from_secs(5));
                assert!(
                    matches!(
                        status,
                        ExitStatus::Code(3) | ExitStatus::Signal(libc::SIGHUP)
                    ),
                    "{status:?}"
                );
                session.kill();
            });
        }
    });
    assert_nothing_survives();
}

#[test]
fn a_hangup_ignoring_leader_is_killed_only_after_the_grace() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    let mut shell = ProcessCleanup::default();
    let session = spawn(
        &spec(
            dir.path(),
            "/bin/sh",
            &[
                "-c",
                "printf '%s\\n' \"$$\" > shell.pid; read -r line || exit; \
                 trap '' HUP; printf ready; exec /bin/sleep 300",
            ],
        ),
        SIZE,
    )
    .unwrap();
    shell.arm(read_pid(&dir.path().join("shell.pid")));
    session.write(b"continue\n").unwrap();
    output_until(&session, b"ready");
    let killed = Instant::now();
    session.kill();
    assert!(killed.elapsed() < Duration::from_millis(100));
    let (_, status) = finish(&session, Duration::from_secs(10));
    let exited = killed.elapsed();
    assert_eq!(status, ExitStatus::Signal(libc::SIGKILL));
    assert!(
        (KILL_GRACE..KILL_GRACE + Duration::from_secs(1)).contains(&exited),
        "Exited after {exited:?}"
    );
    shell.verify_gone("shell", Duration::from_secs(5));
    assert_nothing_survives();
}

#[test]
fn drop_with_a_pinned_hangup_ignoring_job_is_prompt_and_removes_everything() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    let (session, mut shell, mut foreground) = foreground_job(dir.path(), true);
    let started = Instant::now();
    drop(session);
    assert!(started.elapsed() < Duration::from_millis(100));
    // The job ignores SIGHUP, so it must still be alive inside the grace.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        unsafe { libc::kill(foreground.pid.unwrap(), 0) },
        0,
        "job left before the grace"
    );
    shell.verify_gone("shell teardown", KILL_GRACE * 3);
    foreground.verify_gone("job teardown", KILL_GRACE * 3);
    assert_nothing_survives();
}

#[test]
fn a_live_sessions_descriptors_and_kqueues_are_not_inherited_by_a_foreign_spawn() {
    use std::{
        collections::BTreeSet,
        os::{fd::AsRawFd, unix::process::CommandExt},
    };

    fn open() -> BTreeSet<libc::c_int> {
        let listed = fs::read_dir("/dev/fd")
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .collect::<Vec<libc::c_int>>();
        // Drop the listing's own descriptor, which is closed by now.
        listed
            .into_iter()
            .filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1)
            .collect()
    }

    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    // Keep the session's descriptors above the two Darwin ls opens itself.
    let reserve = [(); 4].map(|()| fs::File::open("/dev/null").unwrap());
    // A descriptor without CLOEXEC, which every foreign spawn must list.
    let inherited = unsafe { libc::dup(reserve[0].as_raw_fd()) };
    assert!(inherited > 4);
    let before = open();
    let session = spawn(&spec(dir.path(), "/bin/sleep", &["300"]), SIZE).unwrap();
    let held = &open() - &before;
    let queues = lsof_self()
        .lines()
        .filter(|line| line.split_whitespace().nth(4) == Some("KQUEUE"))
        .filter_map(|line| {
            let fd = line.split_whitespace().nth(3)?;
            fd.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .ok()
        })
        .collect::<BTreeSet<libc::c_int>>();
    assert!(!queues.is_empty(), "the session holds no kqueue");
    assert!(
        queues.is_subset(&held),
        "kqueues {queues:?}, session {held:?}"
    );
    // The master, the slave, the guard socket and the wake kqueue.
    assert!(held.len() >= 4, "session {held:?}");
    for fork in [false, true] {
        let mut ls = Command::new("/bin/ls");
        ls.arg("/dev/fd").stdin(Stdio::null());
        if fork {
            // Force std's fork/exec path instead of posix_spawn.
            unsafe { ls.pre_exec(|| Ok(())) };
        }
        let output = ls.output().unwrap();
        assert!(output.status.success());
        let listed = String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .filter_map(|fd| fd.parse().ok())
            .collect::<BTreeSet<libc::c_int>>();
        assert!(listed.contains(&inherited), "fork {fork}: {listed:?}");
        assert!(
            listed.is_disjoint(&held),
            "fork {fork}: session descriptors {held:?} inherited: {listed:?}"
        );
    }
    unsafe { libc::close(inherited) };
    drop(session);
    assert_nothing_survives();
}
