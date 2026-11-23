use std::{io, mem, time::Duration};

pub(crate) const KILL_GRACE: Duration = Duration::from_secs(2);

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
