#![cfg(target_os = "macos")]
//! This test has its own process because RLIMIT_NOFILE affects all threads.

use std::{
    fs::{self, File},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, Spec,
    pty::{Event, Size, spawn},
};

struct FileLimit(libc::rlimit);

impl FileLimit {
    fn lower() -> Self {
        let resource = libc::RLIMIT_NOFILE;
        let mut original = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(unsafe { libc::getrlimit(resource, &mut original) }, 0);
        let limit = libc::rlimit {
            rlim_cur: original.rlim_cur.min(64),
            rlim_max: original.rlim_max,
        };
        assert_eq!(unsafe { libc::setrlimit(resource, &limit) }, 0);
        Self(original)
    }
}

impl Drop for FileLimit {
    fn drop(&mut self) {
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) }, 0);
    }
}

fn fill_descriptors() -> Vec<File> {
    let mut files = Vec::new();
    loop {
        match File::open("/dev/null") {
            Ok(file) => files.push(file),
            Err(error) if error.raw_os_error() == Some(libc::EMFILE) => return files,
            Err(error) => panic!("opening /dev/null: {error}"),
        }
    }
}

fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

struct ProcessCleanup([Option<libc::pid_t>; 2]);

impl ProcessCleanup {
    fn from_pid_file(path: &Path) -> Self {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(pid) = fs::read_to_string(path)
                .ok()
                .filter(|text| text.ends_with('\n'))
                .and_then(|text| text.trim().parse::<libc::pid_t>().ok())
            {
                assert!(pid > 1);
                return Self([Some(pid), Some(-pid)]);
            }
            assert!(Instant::now() < deadline, "no PID in {}", path.display());
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_gone(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        for target in &mut self.0 {
            let pid = target.unwrap();
            while !gone(pid) {
                assert!(Instant::now() < deadline, "process {pid} survived");
                thread::sleep(Duration::from_millis(5));
            }
            *target = None;
        }
    }
}

impl Drop for ProcessCleanup {
    fn drop(&mut self) {
        for pid in self.0.iter().rev().flatten().copied() {
            if !gone(pid) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

#[test]
fn kill_with_a_full_descriptor_table_waits_only_one_grace() {
    let dir = tempfile::tempdir().unwrap();
    let _limit = FileLimit::lower();
    let session = spawn(
        &Spec {
            program: "/bin/bash".into(),
            args: ["--noprofile", "--norc", "-i"].map(Into::into).into(),
            cwd: dir.path().into(),
            env: [
                ("TERM".into(), "dumb".into()),
                ("INPUTRC".into(), "/dev/null".into()),
            ]
            .into(),
            env_remove: ["ENV", "BASH_ENV", "PROMPT_COMMAND", "SHELLOPTS", "BASHOPTS"]
                .map(Into::into)
                .into(),
        },
        Size { rows: 24, cols: 80 },
    )
    .unwrap();
    session
        .write(b"printf '%s\\n' \"$$\" > shell.pid\n")
        .unwrap();
    let mut shell = ProcessCleanup::from_pid_file(&dir.path().join("shell.pid"));
    session
        .write(
            b"/bin/sh -c 'printf \"%s\\n\" \"$$\" > fg.pid; read -r line || exit; \
              trap \"\" HUP; printf \"job-ready\\n\"; exec /bin/sleep 300'\n",
        )
        .unwrap();
    let mut foreground = ProcessCleanup::from_pid_file(&dir.path().join("fg.pid"));
    let pid = foreground.0[0].unwrap();
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    // Let the foreground job ignore HUP only after arming its cleanup.
    session.write(b"continue\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = Vec::new();
    let marker = b"\r\njob-ready\r\n";
    while !output.windows(marker.len()).any(|window| window == marker) {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(bytes)) => output.extend(bytes),
            result => panic!("{result:?}: {}", String::from_utf8_lossy(&output)),
        }
    }

    let (status, elapsed) = {
        let files = fill_descriptors();
        assert!(!files.is_empty());
        let start = Instant::now();
        session.kill();
        // Observe even a late Exited so teardown completes before the assertion.
        let deadline = start + Duration::from_secs(8);
        let status = loop {
            match session
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Output(_)) => {}
                Ok(Event::Exited(status)) => break status,
                Err(error) => panic!("no Exited under EMFILE: {error}"),
            }
        };
        (status, start.elapsed())
    };

    foreground.assert_gone();
    shell.assert_gone();
    eprintln!("kill to Exited under EMFILE: {elapsed:?} ({status:?}), foreground {pid} gone");
    assert!(matches!(status, ExitStatus::Signal(_)), "{status:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "kill to Exited under EMFILE took {elapsed:?}, expected under 3s"
    );
}
