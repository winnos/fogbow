use std::{
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn recorded_pids(directory: &Path) -> Vec<libc::pid_t> {
    let mut files: Vec<_> = fs::read_dir(directory)
        .expect("launch recording directory")
        .map(|entry| entry.expect("launch record").file_name())
        .collect();
    files.sort_unstable();
    files
        .iter()
        .map(|file| {
            let name = file.to_str().expect("launch record name");
            let pid = name
                .strip_suffix(".pid")
                .expect("PID file")
                .rsplit('-')
                .next()
                .expect("recorded PID")
                .parse()
                .expect("numeric PID");
            assert!(pid > 1, "expected a process group ID");
            pid
        })
        .collect()
}

pub(crate) fn process_group_alive(pid: libc::pid_t) -> bool {
    (unsafe { libc::killpg(pid, 0) == 0 })
        || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn survivors(pids: &[libc::pid_t], timeout: Duration) -> Vec<libc::pid_t> {
    let deadline = Instant::now() + timeout;
    loop {
        let live: Vec<_> = pids
            .iter()
            .copied()
            .filter(|&pid| process_group_alive(pid))
            .collect();
        if live.is_empty() || Instant::now() >= deadline {
            return live;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn assert_process_groups_stopped(pids: &[libc::pid_t]) {
    let live = survivors(pids, Duration::from_secs(5));
    for &pid in &live {
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    let remaining = survivors(&live, Duration::from_secs(5));
    assert!(
        remaining.is_empty(),
        "process groups survived SIGKILL: {remaining:?}"
    );
    assert!(live.is_empty(), "process groups required SIGKILL: {live:?}");
}
