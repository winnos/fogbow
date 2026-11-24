#![cfg(target_os = "macos")]
//! Darwin std creates each pipe and socketpair without CLOEXEC and sets it
//! afterwards. These tests interpose `pipe` and `socketpair` in this binary and,
//! on an armed thread, finish a foreign spawn inside every such window, so the
//! foreign child inherits every descriptor the operation creates.

use std::{
    cell::{Cell, RefCell},
    ffi::c_int,
    fs, io, mem,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{OnceLock, mpsc::RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Event, ExitStatus, Limits, Spec, Termination, collect, spawn};

const LIMITS: Limits = Limits {
    stdout: 1 << 20,
    stderr: 1 << 20,
};

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static STAGED: Cell<usize> = const { Cell::new(0) };
    static ALREADY_CLOEXEC: Cell<usize> = const { Cell::new(0) };
    static RACERS: RefCell<Vec<Child>> = const { RefCell::new(Vec::new()) };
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
        stage(unsafe { [*fds, *fds.add(1)] });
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
        stage(unsafe { [*fds, *fds.add(1)] });
    }
    result
}

/// Start a raw std child, which sweeps nothing, while both new descriptors
/// are still inheritable, and return only once its spawn has returned.
fn stage(fds: [c_int; 2]) {
    if !ARMED.get() {
        return;
    }
    if fds.iter().any(|&fd| is_cloexec(fd)) {
        ALREADY_CLOEXEC.set(ALREADY_CLOEXEC.get() + 1);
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
    // A failed racer leaves STAGED short, which the caller's count assertion reports.
    if let Ok(Ok(child)) = racer {
        RACERS.with_borrow_mut(|racers| racers.push(child));
        STAGED.set(STAGED.get() + 1);
    }
}

fn is_cloexec(fd: c_int) -> bool {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    flags >= 0 && flags & libc::FD_CLOEXEC != 0
}

/// Arms the calling thread; on drop it disarms and kills and reaps every racer.
struct Stage;

impl Stage {
    fn arm() -> Self {
        STAGED.set(0);
        ALREADY_CLOEXEC.set(0);
        ARMED.set(true);
        Self
    }

    fn disarm(&self) -> usize {
        ARMED.set(false);
        assert_eq!(ALREADY_CLOEXEC.get(), 0, "a new pair was already CLOEXEC");
        STAGED.get()
    }

    fn assert_racers_gone(self) {
        let pids = RACERS.with_borrow(|racers| racers.iter().map(Child::id).collect::<Vec<_>>());
        drop(self);
        for pid in pids {
            assert_gone(pid as libc::pid_t);
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        ARMED.set(false);
        for mut racer in RACERS.take() {
            let _ = racer.kill();
            let _ = racer.wait();
        }
    }
}

/// Kills a detached descendant on every path.
struct Detached(Option<libc::pid_t>);

impl Detached {
    fn assert_gone(&mut self) {
        let pid = self.0.take().unwrap();
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert_gone(pid);
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn assert_gone(pid: libc::pid_t) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(unsafe { libc::kill(pid, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
    {
        assert!(Instant::now() < deadline, "process {pid} survived");
        thread::sleep(Duration::from_millis(10));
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
        thread::sleep(Duration::from_millis(10));
    }
}

fn spec(dir: &Path, program: &str, args: &[&str]) -> Spec {
    Spec {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd: dir.to_owned(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        env_remove: vec![],
    }
}

#[test]
fn collect_completes_with_every_descriptor_captured_by_a_foreign_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let cat = spec(dir.path(), "/bin/cat", &[]);
    let stage = Stage::arm();
    let started = Instant::now();
    let result = collect(
        &cat,
        b"hello",
        Duration::from_secs(10),
        LIMITS,
        Termination::Immediate,
    );
    let elapsed = started.elapsed();
    // Wake, stdin, stdout and stderr each pass through a staged window.
    let staged = stage.disarm();
    assert!(staged >= 4, "staged {staged} windows");
    let collected = result.unwrap_or_else(|error| panic!("{error:?} after {elapsed:?}"));
    assert_eq!(collected.code, Some(0));
    assert_eq!(collected.stdout, b"hello");
    stage.assert_racers_gone();
}

#[test]
fn collect_child_does_not_inherit_a_stray_descriptor() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let dir = tempfile::tempdir().unwrap();
    let (read, _write) = io::pipe().unwrap();
    // F_DUPFD leaves CLOEXEC clear, and a high fd avoids the descriptors ls opens.
    let stray = unsafe { libc::fcntl(read.as_raw_fd(), libc::F_DUPFD, 64) };
    assert!(
        stray >= 0,
        "duplicate a stray fd: {}",
        io::Error::last_os_error()
    );
    let stray = unsafe { OwnedFd::from_raw_fd(stray) };
    let collected = collect(
        &spec(dir.path(), "/bin/ls", &["/dev/fd"]),
        b"",
        Duration::from_secs(10),
        LIMITS,
        Termination::Immediate,
    )
    .unwrap();
    assert_eq!(collected.code, Some(0), "{:?}", collected.stderr);
    let descriptors = String::from_utf8(collected.stdout).unwrap();
    let number = stray.as_raw_fd().to_string();
    assert!(
        !descriptors.split_whitespace().any(|fd| fd == number),
        "collect child inherited fd {number}: {descriptors:?}"
    );
}

#[test]
fn stream_reports_exit_with_every_descriptor_captured_by_a_foreign_spawn() {
    let dir = tempfile::tempdir().unwrap();
    // Keep the sleeper in the stream's group until the test has its cleanup guard.
    let script = r#"python3 -c '
import os, pathlib, time
pathlib.Path("child.pid").write_text(str(os.getpid()))
while not pathlib.Path("may-detach").exists():
    time.sleep(0.01)
os.setsid()
pathlib.Path("detached").touch()
os.execv("/bin/sleep", ["/bin/sleep", "60"])
' &
while [ ! -f detached ]; do /bin/sleep 0.01; done
printf out
exit 7"#;
    let stage = Stage::arm();
    // The deadline covers spawn itself: a captured window must not block the caller.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(10);
    let running = spawn(&spec(dir.path(), "/bin/sh", &["-c", script])).unwrap();
    let spawn_took = started.elapsed();
    // Wake, stdout and stderr each pass through a staged window.
    let staged = stage.disarm();
    let mut sleeper = Detached(Some(read_pid(&dir.path().join("child.pid"))));
    fs::write(dir.path().join("may-detach"), b"").unwrap();
    assert!(staged >= 3, "staged {staged} windows");
    assert!(
        Instant::now() < deadline,
        "spawn blocked past the 10 s deadline for {spawn_took:?}"
    );
    let mut stdout = Vec::new();
    let status = loop {
        match running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Stdout(bytes)) => stdout.extend(bytes),
            Ok(Event::Stderr(_)) => {}
            Ok(Event::Exited(status)) => break status,
            Err(RecvTimeoutError::Timeout) => {
                panic!(
                    "no exit within 10 s of spawn (spawn took {spawn_took:?}), stdout {stdout:?}"
                )
            }
            Err(RecvTimeoutError::Disconnected) => panic!("events closed before exit"),
        }
    };
    assert!(
        Instant::now() < deadline,
        "exit reported after the 10 s deadline; spawn took {spawn_took:?}"
    );
    assert_eq!(status, ExitStatus::Code(7));
    assert_eq!(stdout, b"out");
    drop(running);
    sleeper.assert_gone();
    stage.assert_racers_gone();
}
