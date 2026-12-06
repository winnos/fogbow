use std::{
    io,
    os::{fd::OwnedFd, unix::process::ExitStatusExt},
    process::ExitStatus,
    thread,
};

use crate::Spec;

/// Selects the child's standard input for [spawn_clean].
#[must_use]
pub enum SpawnStdin {
    /// Read EOF from the null device.
    Null,
    /// Create a pipe and return its writer to the caller.
    Piped,
    /// Use the caller's descriptor as stdin.
    #[cfg(target_os = "macos")]
    Fd(OwnedFd),
}

/// The child leader and the owned ends of its standard I/O pipes.
#[must_use]
pub struct PipedChild {
    /// Unreaped leader of the child's process group.
    pub pid: ChildPid,
    /// Parent's stdin writer, present for [SpawnStdin::Piped].
    pub stdin: Option<OwnedFd>,
    /// Parent's stdout reader.
    pub stdout: OwnedFd,
    /// Parent's stderr reader.
    pub stderr: OwnedFd,
}

/// The unreaped leader of the process group created by [spawn_clean].
///
/// Dropping it arranges for the leader to be reaped. Signal the group before
/// dropping or waiting if the group needs to be terminated.
#[must_use]
pub struct ChildPid(libc::pid_t);

impl ChildPid {
    /// Return the child's PID, which also identifies its process group.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.0 as u32
    }

    /// Reap this child. Signal the group first if it needs to be terminated.
    pub fn wait(mut self) -> io::Result<ExitStatus> {
        let mut status = 0;
        wait_pid(self.0, &mut status, 0)?;
        self.0 = 0;
        Ok(ExitStatus::from_raw(status))
    }
}

impl Drop for ChildPid {
    fn drop(&mut self) {
        let pid = self.0;
        if pid == 0 || !matches!(wait_pid(pid, &mut 0, libc::WNOHANG), Ok(0)) {
            return;
        }
        if thread::Builder::new()
            .spawn(move || {
                let _ = wait_pid(pid, &mut 0, 0);
            })
            .is_err()
        {
            // No thread can take over the wait, so terminate and reap the leader here.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            let _ = wait_pid(pid, &mut 0, 0);
        }
    }
}

pub(crate) fn wait_pid(
    pid: libc::pid_t,
    status: &mut libc::c_int,
    flags: libc::c_int,
) -> io::Result<libc::pid_t> {
    loop {
        let result = unsafe { libc::waitpid(pid, status, flags) };
        if result >= 0 {
            return Ok(result);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    use super::*;

    #[test]
    fn dropping_an_exited_child_reaps_it() {
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = ChildPid(child.id() as libc::pid_t);
        let exited = crate::unix::observe_exit(pid.id(), 0);
        drop(pid);
        // The std handle also reaps the child if Drop failed to do so.
        let wait = child.wait();
        assert!(exited.unwrap());
        assert!(matches!(wait, Err(error) if error.raw_os_error() == Some(libc::ECHILD)));
    }

    #[test]
    fn dropping_a_running_child_arranges_for_it_to_be_reaped() {
        struct KillOnDrop(Option<ChildPid>);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                if let Some(child) = self.0.take() {
                    crate::unix::signal_group(child.id(), libc::SIGKILL);
                    let _ = child.wait();
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let spec = Spec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "trap '' TERM; printf ready > ready; read -r ignored".into(),
                "tempest-child-reaping".into(),
            ],
            cwd: dir.path().to_owned(),
            env: vec![],
            env_remove: vec![],
        };
        let child = spawn_clean(&spec, SpawnStdin::Piped).unwrap();
        let pid = child.pid.id();
        let mut cleanup = KillOnDrop(Some(child.pid));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !fs::exists(dir.path().join("ready")).unwrap() {
            assert!(Instant::now() < deadline, "child did not become ready");
            thread::sleep(Duration::from_millis(10));
        }
        // TERM requests group termination while the fixture stays blocked on stdin.
        crate::unix::signal_group(pid, libc::SIGTERM);
        assert!(!crate::unix::observe_exit(pid, libc::WNOHANG).unwrap());
        drop(cleanup.0.take());
        drop(child.stdin);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // Observe without taking the zombie from the background reaper.
            if let Err(error) = crate::unix::observe_exit(pid, libc::WNOHANG) {
                assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
                let error = wait_pid(pid as libc::pid_t, &mut 0, libc::WNOHANG).unwrap_err();
                assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
                break;
            }
            if Instant::now() >= deadline {
                panic!("running child {pid} was not reaped after drop");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Start a child in its own process group with piped stdout and stderr.
///
/// On macOS with the spawn chdir action available, the child inherits only its
/// standard I/O descriptors. The caller owns the parent pipe ends and the
/// leader's reaping handle.
pub fn spawn_clean(spec: &Spec, stdin: SpawnStdin) -> io::Result<PipedChild> {
    let Pipes {
        pid,
        stdin,
        stdout,
        stderr,
    } = spawn_pipes(spec, stdin, false)?;
    Ok(PipedChild {
        pid,
        stdin,
        stdout,
        stderr: stderr.expect("separate stderr requested"),
    })
}

pub(crate) struct Pipes {
    pub pid: ChildPid,
    pub stdin: Option<OwnedFd>,
    pub stdout: OwnedFd,
    pub stderr: Option<OwnedFd>,
}

pub(crate) fn spawn_pipes(spec: &Spec, stdin: SpawnStdin, merged: bool) -> io::Result<Pipes> {
    #[cfg(target_os = "macos")]
    if let Some(add_chdir) = apple::add_chdir() {
        return apple::spawn_impl(spec, stdin, add_chdir, merged);
    }
    spawn_std(spec, stdin, merged)
}

fn spawn_std(spec: &Spec, stdin: SpawnStdin, merged: bool) -> io::Result<Pipes> {
    use std::{os::unix::process::CommandExt, process::Stdio};

    let mut command = spec.command();
    command.process_group(0).stdin(match stdin {
        SpawnStdin::Null => Stdio::null(),
        SpawnStdin::Piped => Stdio::piped(),
        #[cfg(target_os = "macos")]
        SpawnStdin::Fd(fd) => Stdio::from(fd),
    });
    let stdout = if merged {
        let (reader, writer) = io::pipe()?;
        command
            .stdout(Stdio::from(writer.try_clone()?))
            .stderr(Stdio::from(writer));
        Some(reader.into())
    } else {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        None
    };
    let mut child = command.spawn()?;
    Ok(Pipes {
        pid: ChildPid(child.id() as libc::pid_t),
        stdin: child.stdin.take().map(Into::into),
        stdout: stdout.unwrap_or_else(|| child.stdout.take().expect("piped stdout").into()),
        stderr: child.stderr.take().map(Into::into),
    })
}

#[cfg(target_os = "macos")]
pub(crate) mod apple {
    use std::{
        collections::BTreeMap,
        env,
        ffi::{CString, OsStr, OsString},
        mem::MaybeUninit,
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::ffi::OsStrExt,
        },
        path, ptr,
        sync::OnceLock,
    };

    use super::*;

    pub(super) type AddChdir = unsafe extern "C" fn(
        *mut libc::posix_spawn_file_actions_t,
        *const libc::c_char,
    ) -> libc::c_int;

    pub(super) fn add_chdir() -> Option<AddChdir> {
        static SYMBOL: OnceLock<Option<AddChdir>> = OnceLock::new();
        *SYMBOL.get_or_init(|| {
            let name = c"posix_spawn_file_actions_addchdir_np";
            let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
            if symbol.is_null() {
                None
            } else {
                // SAFETY: the named symbol has the AddChdir signature.
                Some(unsafe { std::mem::transmute::<*mut libc::c_void, AddChdir>(symbol) })
            }
        })
    }

    pub(super) fn spawn_impl(
        spec: &Spec,
        stdin: SpawnStdin,
        add_chdir: AddChdir,
        merged: bool,
    ) -> io::Result<Pipes> {
        spec.assert_valid_env();
        let argv = std::iter::once(spec.program.as_os_str())
            .chain(spec.args.iter().map(AsRef::as_ref))
            .map(c_string)
            .collect::<io::Result<Vec<_>>>()?;
        let cwd = c_string(spec.cwd.as_os_str())?;
        let env = exec_environment(spec, EnvironmentMode::SpawnClean)?;
        let argv_ptrs = pointers(&argv);
        let envp_ptrs = pointers(&env.entries);

        let mut actions = FileActions::new()?;
        let attrs = Attributes::new()?;
        let (stdin, child_stdin) = match stdin {
            SpawnStdin::Null => (None, None),
            SpawnStdin::Fd(fd) => (None, Some(above_stdio(fd)?)),
            SpawnStdin::Piped => {
                let (reader, writer) = io::pipe()?;
                (Some(writer.into()), Some(above_stdio(reader.into())?))
            }
        };
        let (stdout, child_stdout) = io::pipe()?;
        let child_stdout = above_stdio(child_stdout.into())?;
        let stderr = if merged {
            None
        } else {
            let (reader, writer) = io::pipe()?;
            Some((reader, above_stdio(writer.into())?))
        };

        check(unsafe { add_chdir(&mut actions.0, cwd.as_ptr()) })?;
        match &child_stdin {
            Some(fd) => actions.dup(fd, libc::STDIN_FILENO)?,
            None => check(unsafe {
                libc::posix_spawn_file_actions_addopen(
                    &mut actions.0,
                    libc::STDIN_FILENO,
                    c"/dev/null".as_ptr(),
                    libc::O_RDONLY,
                    0,
                )
            })?,
        }
        actions.dup(&child_stdout, libc::STDOUT_FILENO)?;
        actions.dup(
            stderr.as_ref().map_or(&child_stdout, |(_, writer)| writer),
            libc::STDERR_FILENO,
        )?;
        let spawn_program = |program: &path::Path| {
            let program = c_string(program.as_os_str())?;
            let mut pid = 0;
            // Action fds and the NUL-terminated arrays live through each attempt.
            check(unsafe {
                libc::posix_spawnp(
                    &mut pid,
                    program.as_ptr(),
                    &actions.0,
                    &attrs.0,
                    argv_ptrs.as_ptr(),
                    envp_ptrs.as_ptr(),
                )
            })?;
            Ok(pid)
        };
        let pid = if spec.program.as_os_str().is_empty() || spec.program.is_absolute() {
            spawn_program(&spec.program)?
        } else if spec.program.as_os_str().as_bytes().contains(&b'/') {
            spawn_program(&path::absolute(spec.cwd.join(&spec.program))?)?
        } else {
            if !spec.cwd.metadata()?.is_dir() {
                return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
            }
            // Check search permission as the child would, with effective IDs.
            if unsafe {
                libc::faccessat(libc::AT_FDCWD, cwd.as_ptr(), libc::X_OK, libc::AT_EACCESS)
            } == -1
            {
                return Err(io::Error::last_os_error());
            }
            search_path(spec, &env.path, spawn_program)?
        };
        drop((child_stdin, child_stdout));
        Ok(Pipes {
            pid: ChildPid(pid),
            stdin,
            stdout: stdout.into(),
            stderr: stderr.map(|(reader, _)| reader.into()),
        })
    }

    fn search_path(
        spec: &Spec,
        path_env: &OsStr,
        spawn_program: impl Fn(&path::Path) -> io::Result<libc::pid_t>,
    ) -> io::Result<libc::pid_t> {
        let mut denied = false;
        for entry in env::split_paths(path_env) {
            let candidate = path::absolute(spec.cwd.join(entry).join(&spec.program))?;
            if candidate.metadata().is_err() {
                continue;
            }
            match spawn_program(&candidate) {
                Ok(pid) => return Ok(pid),
                Err(error) => match error.raw_os_error() {
                    Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::ENAMETOOLONG) => {}
                    Some(libc::EACCES) => denied = true,
                    _ => return Err(error),
                },
            }
        }
        Err(io::Error::from_raw_os_error(if denied {
            libc::EACCES
        } else {
            libc::ENOENT
        }))
    }

    pub(crate) fn invalid_input(
        error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, error)
    }

    pub(crate) enum EnvironmentMode {
        SpawnClean,
        Pty,
    }

    pub(crate) struct ExecEnvironment {
        pub(crate) path: OsString,
        pub(crate) entries: Vec<CString>,
    }

    pub(crate) fn exec_environment(
        spec: &Spec,
        mode: EnvironmentMode,
    ) -> io::Result<ExecEnvironment> {
        let mut env = env::vars_os().collect::<BTreeMap<_, _>>();
        let validate_changes = matches!(mode, EnvironmentMode::SpawnClean);
        for (key, value) in &spec.env {
            if validate_changes {
                validate(key.as_bytes())?;
                validate(value.as_bytes())?;
            }
            env.insert(key.clone(), value.clone());
        }
        for key in &spec.env_remove {
            if validate_changes {
                validate(key.as_bytes())?;
            }
            env.remove(key);
        }
        // CString validates the merged environment for the PTY path, as std does.
        let entries = env
            .iter()
            .map(|(key, value)| {
                let mut entry = key.as_bytes().to_vec();
                entry.push(b'=');
                entry.extend_from_slice(value.as_bytes());
                CString::new(entry).map_err(invalid_input)
            })
            .collect::<io::Result<Vec<_>>>()?;
        let path = env
            .remove(OsStr::new("PATH"))
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        Ok(ExecEnvironment { path, entries })
    }

    fn validate(bytes: &[u8]) -> io::Result<()> {
        if bytes.contains(&0) {
            Err(invalid_input("NUL byte in environment"))
        } else {
            Ok(())
        }
    }

    pub(crate) fn c_string(value: &OsStr) -> io::Result<CString> {
        CString::new(value.as_bytes()).map_err(invalid_input)
    }

    pub(crate) fn pointers(strings: &[CString]) -> Vec<*mut libc::c_char> {
        strings
            .iter()
            .map(|value| value.as_ptr().cast_mut())
            .chain(std::iter::once(ptr::null_mut()))
            .collect()
    }

    fn check(errno: libc::c_int) -> io::Result<()> {
        if errno == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(errno))
        }
    }

    fn above_stdio(fd: OwnedFd) -> io::Result<OwnedFd> {
        // Keep dup2 sources distinct from all targets even if stdio was closed.
        if fd.as_raw_fd() > libc::STDERR_FILENO {
            return Ok(fd);
        }
        let dup = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        if dup == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { OwnedFd::from_raw_fd(dup) })
        }
    }

    struct FileActions(libc::posix_spawn_file_actions_t);

    impl FileActions {
        fn new() -> io::Result<Self> {
            let mut actions = MaybeUninit::uninit();
            check(unsafe { libc::posix_spawn_file_actions_init(actions.as_mut_ptr()) })?;
            Ok(Self(unsafe { actions.assume_init() }))
        }

        fn dup(&mut self, fd: &OwnedFd, target: RawFd) -> io::Result<()> {
            check(unsafe {
                libc::posix_spawn_file_actions_adddup2(&mut self.0, fd.as_raw_fd(), target)
            })
        }
    }

    impl Drop for FileActions {
        fn drop(&mut self) {
            unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
        }
    }

    struct Attributes(libc::posix_spawnattr_t);

    impl Attributes {
        fn new() -> io::Result<Self> {
            let mut attrs = MaybeUninit::uninit();
            check(unsafe { libc::posix_spawnattr_init(attrs.as_mut_ptr()) })?;
            let mut attrs = Self(unsafe { attrs.assume_init() });
            let flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                | libc::POSIX_SPAWN_SETPGROUP
                | libc::POSIX_SPAWN_SETSIGDEF;
            let mut signals = 0;
            unsafe {
                libc::sigemptyset(&mut signals);
                libc::sigaddset(&mut signals, libc::SIGPIPE);
                check(libc::posix_spawnattr_setsigdefault(&mut attrs.0, &signals))?;
                check(libc::posix_spawnattr_setpgroup(&mut attrs.0, 0))?;
                check(libc::posix_spawnattr_setflags(&mut attrs.0, flags as _))?;
            }
            Ok(attrs)
        }
    }

    impl Drop for Attributes {
        fn drop(&mut self) {
            unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
        }
    }
}

impl ChildPid {
    /// Check for exit without reaping the leader or releasing its group ID.
    pub fn has_exited(&self) -> io::Result<bool> {
        crate::unix::observe_exit(self.id(), libc::WNOHANG)
    }

    /// Kill the process group while this handle still owns the leader.
    pub fn kill_group(&self) {
        crate::unix::signal_group(self.id(), libc::SIGKILL);
    }
}
