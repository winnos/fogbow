#![cfg(unix)]

use std::{
    io, mem,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    ptr,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, ProcessError, Spec,
    pty::{Event, Session, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };

fn command(dir: &Path, program: &str, args: &[&str]) -> Spec {
    Spec {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd: dir.to_owned(),
        env: vec![
            ("HOME".into(), dir.as_os_str().into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("TERM".into(), "dumb".into()),
            ("PS1".into(), "pty-test> ".into()),
            ("INPUTRC".into(), "/dev/null".into()),
        ],
        env_remove: ["ENV", "BASH_ENV", "PROMPT_COMMAND", "SHELLOPTS", "BASHOPTS"]
            .map(Into::into)
            .into(),
    }
}

fn receive(session: &Session, needle: Option<&str>) -> (String, Option<ExitStatus>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = Vec::new();
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output)))
        {
            Event::Output(data) => {
                output.extend(data);
                if needle.is_some_and(|needle| {
                    output
                        .windows(needle.len())
                        .any(|part| part == needle.as_bytes())
                }) {
                    return (String::from_utf8(output).unwrap(), None);
                }
            }
            Event::Exited(status) => {
                assert!(
                    needle.is_none(),
                    "exited with {status:?}, output {output:?}"
                );
                return (String::from_utf8(output).unwrap(), Some(status));
            }
        }
    }
}

struct IgnoredInterrupt(libc::sigaction);

impl IgnoredInterrupt {
    fn set() -> Self {
        unsafe {
            let mut action: libc::sigaction = mem::zeroed();
            action.sa_sigaction = libc::SIG_IGN;
            assert_eq!(libc::sigemptyset(&mut action.sa_mask), 0);
            let mut old = mem::MaybeUninit::uninit();
            assert_eq!(libc::sigaction(libc::SIGINT, &action, old.as_mut_ptr()), 0);
            Self(old.assume_init())
        }
    }
}

impl Drop for IgnoredInterrupt {
    fn drop(&mut self) {
        unsafe { libc::sigaction(libc::SIGINT, &self.0, ptr::null_mut()) };
    }
}

struct BlockedInterrupt(libc::sigset_t);

impl BlockedInterrupt {
    fn set() -> Self {
        unsafe {
            let mut blocked = mem::zeroed();
            assert_eq!(libc::sigemptyset(&mut blocked), 0);
            assert_eq!(libc::sigaddset(&mut blocked, libc::SIGINT), 0);
            let mut old = mem::MaybeUninit::uninit();
            assert_eq!(
                libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, old.as_mut_ptr()),
                0
            );
            Self(old.assume_init())
        }
    }
}

impl Drop for BlockedInterrupt {
    fn drop(&mut self) {
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, ptr::null_mut()) };
    }
}

#[test]
fn pty_children_have_clean_descriptors_and_signals() {
    let dir = tempfile::tempdir().unwrap();
    check_descriptors(dir.path());
    check_signals(dir.path());
}

fn check_descriptors(dir: &Path) {
    let mut pipe = [-1; 2];
    let pipe = unsafe {
        assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
        pipe.map(|fd| OwnedFd::from_raw_fd(fd))
    };
    for fd in &pipe {
        assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) }, 0);
    }
    let ls = spawn(&command(dir, "/bin/ls", &["/dev/fd"]), SIZE).unwrap();
    let (output, status) = receive(&ls, None);
    assert_eq!(status, Some(ExitStatus::Code(0)));
    // Darwin ls also opens the working directory while traversing /dev/fd.
    let expected: &[&str] = if cfg!(target_os = "macos") {
        &["0", "1", "2", "3", "4"]
    } else {
        &["0", "1", "2", "3"]
    };
    assert_eq!(output.split_whitespace().collect::<Vec<_>>(), expected);
    drop(pipe);

    assert!(matches!(
        spawn(&command(dir, "./missing", &[]), SIZE),
        Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound
    ));
}

fn check_signals(dir: &Path) {
    {
        let _ignored = IgnoredInterrupt::set();
        let bash = spawn(
            &command(dir, "/bin/bash", &["--noprofile", "--norc", "-i"]),
            SIZE,
        )
        .unwrap();
        receive(&bash, Some("pty-test> "));
        bash.write(b"sh -c 'printf \"sleep-%s\\n\" ready; exec sleep 30'\n")
            .unwrap();
        receive(&bash, Some("\r\nsleep-ready\r\n"));
        bash.write(b"\x03").unwrap();
        receive(&bash, Some("pty-test> "));
        bash.write(b"echo rc=$?; exit\n").unwrap();
        let (output, status) = receive(&bash, None);
        assert!(output.contains("\r\nrc=130\r\n"), "{output}");
        assert_eq!(status, Some(ExitStatus::Code(0)));
    }

    // Exec sleep directly so a shell cannot change the inherited mask.
    let _blocked = BlockedInterrupt::set();
    let sleep = spawn(&command(dir, "/bin/sleep", &["30"]), SIZE).unwrap();
    sleep.write(b"\x03").unwrap();
    assert_eq!(
        receive(&sleep, None).1,
        Some(ExitStatus::Signal(libc::SIGINT))
    );
}
