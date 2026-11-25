#![cfg(target_os = "macos")]
//! Stage a shell exit between Session::kill's foreground lookup and PID write.

use std::{
    cell::Cell,
    io, mem,
    os::fd::RawFd,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, Spec,
    pty::{Event, Session, Size, spawn},
};

struct Race {
    shell: libc::pid_t,
    foreground: libc::pid_t,
    guard: libc::pid_t,
}

thread_local! {
    static RACE: Cell<Option<Race>> = const { Cell::new(None) };
    static STAGED: Cell<bool> = const { Cell::new(false) };
}

/// # Safety
///
/// `fd` is passed through to libc's `tcgetpgrp`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcgetpgrp(fd: RawFd) -> libc::pid_t {
    let symbol = unsafe { libc::dlsym(libc::RTLD_NEXT, c"tcgetpgrp".as_ptr()) };
    if symbol.is_null() {
        std::process::abort();
    }
    let real: unsafe extern "C" fn(RawFd) -> libc::pid_t = unsafe { mem::transmute(symbol) };
    let foreground = unsafe { real(fd) };
    if let Some(race) = RACE.take()
        && foreground == race.foreground
        && unsafe { libc::kill(race.shell, libc::SIGKILL) } == 0
    {
        let mut info = unsafe { mem::zeroed() };
        // Session::kill still holds the mutex, so its waiter cannot reap the shell.
        let exited = unsafe {
            libc::waitid(
                libc::P_PID,
                race.shell as _,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        } == 0;
        STAGED.set(exited);
        // The old guard leaves on shell exit. Allow it to disappear before
        // handing back the saved group. The fixed guard waits for our write.
        wait_gone(race.guard, Duration::from_secs(1));
    }
    foreground
}

fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) }) == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn wait_gone(pid: libc::pid_t, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

struct Job(Option<libc::pid_t>);

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(pid) = self.0
            && !gone(pid)
        {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            wait_gone(pid, Duration::from_secs(5));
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
            event => panic!("waiting for {needle:?}: {event:?}, output: {output:?}"),
        }
    }
}

fn pid(dir: &std::path::Path, file: &str) -> libc::pid_t {
    let pid = std::fs::read_to_string(dir.join(file))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    pid
}

fn guard_in_group(shell: libc::pid_t) -> libc::pid_t {
    let output = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,pgid="])
        .output()
        .unwrap();
    assert!(output.status.success());
    let list = String::from_utf8(output.stdout).unwrap();
    let guards = list
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse::<libc::pid_t>().ok()?;
            let group = fields.next()?.parse::<libc::pid_t>().ok()?;
            (group == shell && pid != shell).then_some(pid)
        })
        .collect::<Vec<_>>();
    assert_eq!(guards.len(), 1, "guard in shell group {shell}: {guards:?}");
    guards[0]
}

#[test]
fn kill_removes_the_foreground_job_when_the_shell_exits_before_the_pid_write() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let session = spawn(
        &Spec {
            program: "/bin/bash".into(),
            args: ["--noprofile", "--norc", "-i"].map(Into::into).into(),
            cwd: dir.to_owned(),
            env: vec![
                ("HOME".into(), dir.as_os_str().into()),
                ("TERM".into(), "dumb".into()),
                ("PS1".into(), "pty-test> ".into()),
                ("INPUTRC".into(), "/dev/null".into()),
            ],
            env_remove: ["ENV", "BASH_ENV", "PROMPT_COMMAND", "SHELLOPTS", "BASHOPTS"]
                .map(Into::into)
                .into(),
        },
        Size { rows: 24, cols: 80 },
    )
    .unwrap();
    output_until(&session, b"pty-test> ");
    session
        .write(
            b"printf '%s\\n' \"$$\" > shell.pid; /bin/sh -c \
              'printf \"%s\\n\" \"$$\" > fg.pid; printf \"job-started\\n\"; read -r line || exit; \
              trap \"\" HUP; printf \"job-ready\\n\"; exec /bin/sleep 300'\n",
        )
        .unwrap();
    output_until(&session, b"\r\njob-started\r\n");
    let foreground = pid(dir, "fg.pid");
    let mut job = Job(Some(foreground));
    let shell = pid(dir, "shell.pid");
    assert_eq!(unsafe { libc::getpgid(foreground) }, foreground);
    let guard = guard_in_group(shell);
    // Install emergency cleanup before allowing the job to ignore HUP.
    session.write(b"continue\n").unwrap();
    output_until(&session, b"\r\njob-ready\r\n");

    RACE.set(Some(Race {
        shell,
        foreground,
        guard,
    }));
    session.kill();
    assert!(STAGED.get(), "shell did not exit during tcgetpgrp");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Output(_) => {}
            Event::Exited(status) => break status,
        }
    };
    assert_eq!(status, ExitStatus::Signal(libc::SIGKILL));
    assert!(
        wait_gone(foreground, Duration::from_secs(1)),
        "foreground {foreground} survived Exited(SIGKILL)"
    );
    job.0 = None;
}
