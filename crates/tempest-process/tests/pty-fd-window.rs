#![cfg(target_os = "macos")]
//! Stage a foreign std spawn during the macOS PTY descriptor windows.
//! Run with `--test-threads=1 --nocapture` for isolated timing measurements.

use std::{
    backtrace::Backtrace,
    cell::{Cell, RefCell},
    ffi::c_int,
    fs, io, mem,
    path::Path,
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, ProcessError, Spec,
    pty::{Event, Session, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };
const KILL_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Pipe,
    Socketpair,
}

#[derive(Clone, Copy)]
enum Target {
    Every,
    Kind(Kind),
}

struct Window {
    kind: Kind,
    fds: [c_int; 2],
    already_cloexec: bool,
    creator: Option<Backtrace>,
}

struct Holder {
    pid: libc::pid_t,
    release: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static TARGET: Cell<Option<Target>> = const { Cell::new(None) };
    static HOLD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static SHORT_EXEC_HOLD: Cell<bool> = const { Cell::new(false) };
    static TRACE: Cell<bool> = const { Cell::new(false) };
    static WINDOWS: RefCell<Vec<Window>> = const { RefCell::new(Vec::new()) };
    static HOLDERS: RefCell<Vec<Holder>> = const { RefCell::new(Vec::new()) };
}

type PipeFn = unsafe extern "C" fn(*mut c_int) -> c_int;
type SocketpairFn = unsafe extern "C" fn(c_int, c_int, c_int, *mut c_int) -> c_int;

fn next_symbol(name: &std::ffi::CStr) -> usize {
    let symbol = unsafe { libc::dlsym(libc::RTLD_NEXT, name.as_ptr()) };
    assert!(!symbol.is_null(), "no next {name:?}");
    symbol as usize
}

/// # Safety
///
/// `fds` must point to two writable `c_int`s, as for libc `pipe`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pipe(fds: *mut c_int) -> c_int {
    static REAL: OnceLock<usize> = OnceLock::new();
    let real: PipeFn = unsafe { mem::transmute(*REAL.get_or_init(|| next_symbol(c"pipe"))) };
    let result = unsafe { real(fds) };
    if result == 0 {
        stage(Kind::Pipe, unsafe { [*fds, *fds.add(1)] });
    }
    result
}

/// # Safety
///
/// `fds` must point to two writable `c_int`s, as for libc `socketpair`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn socketpair(
    domain: c_int,
    kind: c_int,
    protocol: c_int,
    fds: *mut c_int,
) -> c_int {
    static REAL: OnceLock<usize> = OnceLock::new();
    let real: SocketpairFn =
        unsafe { mem::transmute(*REAL.get_or_init(|| next_symbol(c"socketpair"))) };
    let result = unsafe { real(domain, kind, protocol, fds) };
    if result == 0 {
        stage(Kind::Socketpair, unsafe { [*fds, *fds.add(1)] });
    }
    result
}

/// Record every window on the armed thread. Inside the selected one, start a
/// raw std child (posix_spawn without CLOEXEC_DEFAULT, like an LSP server
/// launch) so it inherits both new descriptors, and return once it runs.
fn stage(kind: Kind, fds: [c_int; 2]) {
    if !ARMED.get() {
        return;
    }
    let seen_kind = WINDOWS.with_borrow(|windows| windows.iter().any(|window| window.kind == kind));
    let selected = match TARGET.get() {
        Some(Target::Every) => true,
        Some(Target::Kind(target)) => target == kind && !seen_kind,
        None => false,
    };
    let already_cloexec = fds.iter().any(|&fd| is_cloexec(fd));
    let creator = TRACE.get().then(Backtrace::force_capture);
    WINDOWS.with_borrow_mut(|windows| {
        windows.push(Window {
            kind,
            fds,
            already_cloexec,
            creator,
        })
    });
    if !selected || already_cloexec {
        return;
    }
    let racer = thread::spawn(|| {
        Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    })
    .join();
    // A failed racer leaves no holder, which the caller's assertion reports.
    if let Ok(Ok(mut child)) = racer {
        let pid = child.id() as libc::pid_t;
        // In the grace test, let spawn return while the earlier wake holder
        // is still alive. The original exec-error pipe is the second pipe.
        let hold = if SHORT_EXEC_HOLD.get() && kind == Kind::Pipe && seen_kind {
            Duration::from_secs(1)
        } else {
            HOLD.get()
        };
        let (release, released) = mpsc::channel::<()>();
        let thread = thread::spawn(move || {
            let deadline = Instant::now() + hold;
            // lsof is a foreign spawn too: start it only after pty::spawn has
            // passed its later windows, so it cannot capture one of them.
            if released.recv_timeout(Duration::from_millis(500)).is_err() {
                eprintln!("holder {pid} descriptors:\n{}", descriptors(pid));
                let _ = released.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        HOLDERS.with_borrow_mut(|holders| {
            holders.push(Holder {
                pid,
                release,
                thread: Some(thread),
            })
        });
    }
}

fn is_cloexec(fd: c_int) -> bool {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    flags >= 0 && flags & libc::FD_CLOEXEC != 0
}

fn descriptors(pid: libc::pid_t) -> String {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-a", "-p", &pid.to_string(), "-d", "3-63"])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
        Err(error) => format!("lsof failed: {error}"),
    }
}

/// Arms the calling thread; on drop it disarms, kills and reaps every holder.
struct Stage {
    _serial: MutexGuard<'static, ()>,
}

impl Stage {
    fn arm(target: Option<Target>, hold: Duration, trace: bool) -> Self {
        static SERIAL: Mutex<()> = Mutex::new(());
        let serial = SERIAL.lock().unwrap_or_else(|error| error.into_inner());
        WINDOWS.take();
        TARGET.set(target);
        HOLD.set(hold);
        TRACE.set(trace);
        SHORT_EXEC_HOLD.set(false);
        ARMED.set(true);
        Self { _serial: serial }
    }

    fn disarm(&self) -> Vec<Window> {
        ARMED.set(false);
        let windows = WINDOWS.take();
        assert!(
            windows.iter().all(|window| !window.already_cloexec),
            "a new pair was already CLOEXEC"
        );
        let holders = HOLDERS.with_borrow(Vec::len);
        let expected = match TARGET.get() {
            Some(Target::Every) => {
                assert!(!windows.is_empty(), "no descriptor window staged");
                windows.len()
            }
            Some(Target::Kind(_)) => 1,
            None => 0,
        };
        assert_eq!(holders, expected, "holders");
        windows
    }

    fn assert_holders_gone(self) {
        let pids = HOLDERS.with_borrow(|holders| holders.iter().map(|h| h.pid).collect::<Vec<_>>());
        drop(self);
        for pid in pids {
            assert_gone(pid);
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        ARMED.set(false);
        for mut holder in HOLDERS.take() {
            let _ = holder.release.send(());
            let _ = holder.thread.take().unwrap().join();
        }
    }
}

/// Kills the fixture's process group if the test exits before checking it.
struct ProcessGuard(Option<libc::pid_t>);

impl ProcessGuard {
    fn assert_gone(mut self) -> Instant {
        let pid = self.0.unwrap();
        assert_gone(-pid);
        assert_gone(pid);
        self.0 = None;
        Instant::now()
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

fn gone(target: libc::pid_t) -> bool {
    (unsafe { libc::kill(target, 0) }) == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn assert_gone(target: libc::pid_t) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !gone(target) {
        assert!(Instant::now() < deadline, "process {target} survived");
        thread::sleep(Duration::from_millis(5));
    }
}

fn assert_guard_forks_gone() {
    let me = std::process::id().to_string();
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let output = Command::new("/bin/ps")
            .args(["-A", "-o", "pid=,comm="])
            .output()
            .unwrap();
        assert!(output.status.success());
        let listing = String::from_utf8_lossy(&output.stdout);
        let rows = || {
            listing.lines().filter_map(|line| {
                let (pid, command) = line.trim().split_once(char::is_whitespace)?;
                Some((pid, command.trim_start()))
            })
        };
        let (_, binary) = rows().find(|&(pid, _)| pid == me).unwrap();
        let forks: Vec<_> = rows()
            .filter(|&(pid, command)| pid != me && command == binary)
            .collect();
        if forks.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "surviving guard forks: {forks:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn read_pid(path: &Path) -> libc::pid_t {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .filter(|&pid| pid > 1)
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "no pid in {}", path.display());
        thread::sleep(Duration::from_millis(5));
    }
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

fn exited_at(session: &Session, timeout: Duration) -> (ExitStatus, Instant) {
    let deadline = Instant::now() + timeout;
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(_)) => {}
            Ok(Event::Exited(status)) => return (status, Instant::now()),
            Err(error) => panic!("no exit within {timeout:?}: {error}"),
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
            Ok(Event::Output(data)) => output.extend(data),
            Ok(Event::Exited(status)) => panic!("exited with {status:?}, output {output:?}"),
            Err(error) => panic!("{error}: {}", String::from_utf8_lossy(&output)),
        }
    }
}

#[derive(Debug)]
struct Natural {
    spawn: Duration,
    group_gone_after_exit: Duration,
}

/// A shell that records its PID (its session and group ID) and exits at once.
fn run_natural(target: Option<Target>, hold: Duration) -> Natural {
    let dir = tempfile::tempdir().unwrap();
    let stage = Stage::arm(target, hold, false);
    let started = Instant::now();
    let session = spawn(
        &spec(
            dir.path(),
            "/bin/sh",
            &["-c", "printf '%s\\n' \"$$\" > shell.pid"],
        ),
        SIZE,
    )
    .unwrap();
    let returned = Instant::now();
    stage.disarm();
    let group = read_pid(&dir.path().join("shell.pid"));
    let shell = ProcessGuard(Some(group));
    let (status, exited) = exited_at(&session, Duration::from_secs(15));
    assert_eq!(status, ExitStatus::Code(0));
    drop(session);
    let group_gone = shell.assert_gone();
    stage.assert_holders_gone();
    Natural {
        spawn: returned - started,
        group_gone_after_exit: group_gone - exited,
    }
}

/// An interactive bash with a HUP-ignoring foreground job in its own group,
/// torn down by Session::kill.
fn run_killed(target: Option<Target>, hold: Duration) -> Duration {
    let dir = tempfile::tempdir().unwrap();
    let stage = Stage::arm(target, hold, false);
    let session = spawn(
        &spec(dir.path(), "/bin/bash", &["--noprofile", "--norc", "-i"]),
        SIZE,
    )
    .unwrap();
    stage.disarm();
    output_until(&session, b"pty-test> ");
    session
        .write(
            b"printf '%s\\n' \"$$\" > shell.pid; /bin/sh -c \
              'trap \"\" HUP; printf \"%s\\n\" \"$$\" > fg.pid; printf \"job-ready\\n\"; exec sleep 300'\n",
        )
        .unwrap();
    let shell = ProcessGuard(Some(read_pid(&dir.path().join("shell.pid"))));
    let foreground = read_pid(&dir.path().join("fg.pid"));
    let job = ProcessGuard(Some(foreground));
    output_until(&session, b"\r\njob-ready\r\n");
    assert_eq!(unsafe { libc::getpgid(foreground) }, foreground);
    let killed = Instant::now();
    session.kill();
    let (status, exited) = exited_at(&session, Duration::from_secs(15));
    assert!(matches!(status, ExitStatus::Signal(_)), "{status:?}");
    job.assert_gone();
    drop(session);
    shell.assert_gone();
    stage.assert_holders_gone();
    exited - killed
}

/// Only `pipe` and `socketpair` calls are recorded here. The harness leaves
/// `openpty` uninterposed.
#[test]
fn windows_are_created_in_this_order() {
    let dir = tempfile::tempdir().unwrap();
    let stage = Stage::arm(None, Duration::ZERO, true);
    let session = spawn(
        &spec(
            dir.path(),
            "/bin/sh",
            &["-c", "printf '%s\\n' \"$$\" > shell.pid"],
        ),
        SIZE,
    )
    .unwrap();
    let windows = stage.disarm();
    let shell = ProcessGuard(Some(read_pid(&dir.path().join("shell.pid"))));
    let (status, _) = exited_at(&session, Duration::from_secs(10));
    assert_eq!(status, ExitStatus::Code(0));
    drop(session);
    shell.assert_gone();
    let expected = [(Kind::Socketpair, "UnixStream>::pair")];
    assert_eq!(
        windows.iter().map(|window| window.kind).collect::<Vec<_>>(),
        expected.map(|(kind, _)| kind)
    );
    for (index, (window, (kind, frame))) in windows.iter().zip(expected).enumerate() {
        let trace = window.creator.as_ref().unwrap().to_string();
        let caller = trace
            .lines()
            .find(|line| line.contains(frame))
            .unwrap_or_else(|| panic!("window {index} not from {frame}:\n{trace}"));
        eprintln!(
            "PROBE window {index}: {:?} fds {:?} from {}",
            window.kind,
            window.fds,
            caller.trim()
        );
        assert_eq!(window.kind, kind);
    }
    stage.assert_holders_gone();
}

const NATURAL_HOLD: Duration = Duration::from_secs(3);
const KILL_HOLD: Duration = Duration::from_secs(7);

#[test]
fn spawn_returns_while_a_foreign_child_holds_the_exec_error_pipe() {
    let baseline = run_natural(None, NATURAL_HOLD);
    let held = run_natural(Some(Target::Every), NATURAL_HOLD);
    eprintln!(
        "PROBE case 1 exec-error pipe, hold {NATURAL_HOLD:?}\n  without: {baseline:?}\n  with:    {held:?}"
    );
    assert!(
        held.spawn < Duration::from_secs(1),
        "spawn blocked {:?}",
        held.spawn
    );
}

#[test]
fn guard_leaves_with_the_shell_while_a_foreign_child_holds_its_socket() {
    let baseline = run_natural(None, NATURAL_HOLD);
    let held = run_natural(Some(Target::Kind(Kind::Socketpair)), NATURAL_HOLD);
    eprintln!(
        "PROBE case 3 guard socket, natural exit, hold {NATURAL_HOLD:?}\n  without: {baseline:?}\n  with:    {held:?}"
    );
    assert!(
        held.group_gone_after_exit < Duration::from_secs(1),
        "the session's group outlived the shell by {:?}",
        held.group_gone_after_exit
    );
}

#[test]
fn kill_is_not_delayed_while_a_foreign_child_holds_the_guard_socket() {
    let baseline = run_killed(None, KILL_HOLD);
    let held = run_killed(Some(Target::Kind(Kind::Socketpair)), KILL_HOLD);
    eprintln!(
        "PROBE case 3 guard socket, kill, hold {KILL_HOLD:?}\n  without: {baseline:?}\n  with:    {held:?}"
    );
    assert!(
        held < KILL_GRACE + Duration::from_secs(1),
        "Exited after {held:?}",
    );
}

struct Grace {
    hangup_after_kill: Option<Duration>,
    exited_after_kill: Duration,
}

/// A HUP-ignoring session leader blocked reading its terminal. Session::kill
/// releases the master at once, so the read sees EOF during the grace, long
/// before the SIGKILL escalation.
fn run_grace(target: Option<Target>, hold: Duration) -> Grace {
    let dir = tempfile::tempdir().unwrap();
    let stage = Stage::arm(target, hold, false);
    SHORT_EXEC_HOLD.set(true);
    let session = spawn(
        &spec(
            dir.path(),
            "/bin/sh",
            &[
                "-c",
                "trap '' HUP; printf '%s\\n' \"$$\" > shell.pid; printf ready; \
                 read -r line; : > hangup; exec /bin/sleep 30",
            ],
        ),
        SIZE,
    )
    .unwrap();
    stage.disarm();
    output_until(&session, b"ready");
    let shell = ProcessGuard(Some(read_pid(&dir.path().join("shell.pid"))));
    let killed = Instant::now();
    session.kill();
    let hangup = dir.path().join("hangup");
    let mut hangup_after_kill = None;
    let deadline = killed + Duration::from_secs(15);
    let (status, exited) = loop {
        if hangup_after_kill.is_none() && hangup.exists() {
            hangup_after_kill = Some(killed.elapsed());
        }
        match session.events().recv_timeout(Duration::from_millis(5)) {
            Ok(Event::Exited(status)) => break (status, Instant::now()),
            Ok(Event::Output(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(error) => panic!("{error}"),
        }
        assert!(Instant::now() < deadline, "no exit after kill");
    };
    if hangup_after_kill.is_none() && hangup.exists() {
        hangup_after_kill = Some(killed.elapsed());
    }
    assert_eq!(status, ExitStatus::Signal(libc::SIGKILL));
    drop(session);
    shell.assert_gone();
    stage.assert_holders_gone();
    Grace {
        hangup_after_kill,
        exited_after_kill: exited - killed,
    }
}

#[test]
fn kill_hangs_up_the_terminal_during_the_grace_while_a_foreign_child_holds_the_wake_pipe() {
    let baseline = run_grace(None, KILL_HOLD);
    let held = run_grace(Some(Target::Every), KILL_HOLD);
    eprintln!(
        "PROBE case 2 wake pipe, hold {KILL_HOLD:?}\n  without: hangup {:?}, exit {:?}\n  with:    hangup {:?}, exit {:?}",
        baseline.hangup_after_kill,
        baseline.exited_after_kill,
        held.hangup_after_kill,
        held.exited_after_kill,
    );
    assert!(
        held.hangup_after_kill
            .is_some_and(|after| after < Duration::from_secs(1)),
        "the terminal was not hung up during the grace: {:?}",
        held.hangup_after_kill,
    );
}

/// The exec error and return-time assertions also passed on the base revision.
#[test]
fn spawn_reports_an_exec_failure_while_a_foreign_child_holds_every_window() {
    let dir = tempfile::tempdir().unwrap();
    let stage = Stage::arm(Some(Target::Every), NATURAL_HOLD, false);
    let start = Instant::now();
    let result = spawn(&spec(dir.path(), "./missing", &[]), SIZE);
    let elapsed = start.elapsed();
    stage.disarm();
    // Check before releasing the holders, since their exit could unblock EOF.
    assert_guard_forks_gone();
    HOLDERS.with_borrow(|holders| assert!(holders.iter().all(|holder| !gone(holder.pid))));
    stage.assert_holders_gone();
    let error = match result {
        Err(ProcessError::Spawn(error)) => error,
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("missing program launched"),
    };
    eprintln!("PROBE exec failure: {:?} after {elapsed:?}", error.kind());
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        elapsed < Duration::from_secs(1),
        "spawn blocked {elapsed:?}"
    );
}
