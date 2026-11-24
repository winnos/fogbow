use std::{io, mem, os::fd::RawFd, time::Duration};

pub(crate) const KILL_GRACE: Duration = Duration::from_secs(2);
const FD_SWEEP_LIMIT: libc::rlim_t = 10240;

/// Prepare a `pre_exec` hook that closes inherited non-CLOEXEC descriptors
/// above stderr and below the lower of the descriptor limit and 10240.
/// The limit is read in the parent. The hook only calls `fcntl` and `close`.
pub fn close_inherited_fds_on_exec()
-> io::Result<impl FnMut() -> io::Result<()> + Send + Sync + 'static> {
    let limit = fd_limit()?;
    Ok(move || {
        close_inherited_fds(limit);
        Ok(())
    })
}

pub(crate) fn fd_limit() -> io::Result<RawFd> {
    let mut limit = mem::MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { limit.assume_init() }.rlim_cur.min(RawFd::MAX as _) as RawFd)
}

pub(crate) fn close_inherited_fds(limit: RawFd) {
    for fd in 3..limit.min(FD_SWEEP_LIMIT as RawFd) {
        // Leave CLOEXEC descriptors, including Command's exec-error pipe, for exec.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            unsafe { libc::close(fd) };
        }
    }
}

/// The caller keeps the group leader unreaped for the duration of this call.
pub(crate) fn signal_group(pid: u32, signal: libc::c_int) {
    unsafe { libc::killpg(pid as libc::pid_t, signal) };
}

/// Observe an exited leader without releasing its process group ID.
pub(crate) fn observe_exit(pid: u32, flags: libc::c_int) -> io::Result<bool> {
    loop {
        // POSIX leaves si_pid zero for a WNOHANG wait with no exit to report.
        let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | flags,
            )
        };
        if result == 0 {
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn waitid_observes_exit_without_reaping() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        assert!(observe_exit(child.id(), 0).unwrap());
        assert!(observe_exit(child.id(), libc::WNOHANG).unwrap());
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }
}
