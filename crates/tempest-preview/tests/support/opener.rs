use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};
use tempest_preview::{BrowserCommand, launch};
use tempfile::TempDir;

const PID_WAIT: Duration = Duration::from_secs(5);
const EXIT_WAIT: Duration = Duration::from_secs(2);

pub struct Opener {
    child: PidGuard,
    root: TempDir,
}

impl Opener {
    pub fn new(last_command: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("xdg-open.body"),
            format!(
                "name=${{0%.body}}\nprintf '%s\\n' \"$$\" > \"$name.pid\" || exit 1\nprintf '%s\\n' \"$@\" > \"$name.args\"\nexec {last_command}\n"
            ),
        )
        .unwrap();
        fs::hard_link(dispatcher(), root.path().join("xdg-open")).unwrap();
        Self {
            child: PidGuard::new(root.path().join("xdg-open.pid")),
            root,
        }
    }

    pub fn directory(&self) -> &Path {
        self.root.path()
    }

    pub fn launch(&mut self, command: &BrowserCommand) {
        self.child.armed = true;
        launch(command).unwrap();
    }

    pub fn pid(&mut self) -> libc::pid_t {
        self.child.pid()
    }

    pub fn args(&self) -> String {
        fs::read_to_string(self.directory().join("xdg-open.args")).unwrap()
    }

    pub fn kill(&mut self) {
        kill_group(self.pid());
    }

    pub fn assert_gone(&mut self) {
        self.child.assert_gone();
    }
}

fn dispatcher() -> &'static Path {
    const SHIM: &str = r#"#!/bin/sh
if [ "$1" = --warm-dispatcher ]; then
    printf '%s\n' "$$" > "$2"
    exec /bin/sh -c 'exit 0'
fi
exec /bin/sh "$0.body" "$@"
"#;
    static WARM: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &WARM
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("dispatcher");
            fs::write(&path, SHIM).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
            let mut child = PidGuard::new(dir.path().join("warm.pid"));
            child.armed = true;
            let status = Command::new(&path)
                .arg("--warm-dispatcher")
                .arg(&child.marker)
                .process_group(0)
                .status()
                .unwrap();
            assert!(status.success());
            child.assert_gone();
            (dir, path)
        })
        .1
}

struct PidGuard {
    marker: PathBuf,
    armed: bool,
    checked: bool,
    pid: Option<libc::pid_t>,
}

impl PidGuard {
    fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            armed: false,
            checked: false,
            pid: None,
        }
    }

    fn wait_for_pid(&mut self) -> Option<libc::pid_t> {
        if self.pid.is_none() {
            let deadline = Instant::now() + PID_WAIT;
            while Instant::now() < deadline {
                if let Ok(output) = fs::read_to_string(&self.marker)
                    && let Ok(pid) = output.trim().parse::<libc::pid_t>()
                    && pid > 1
                {
                    self.pid = Some(pid);
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        self.pid
    }

    fn pid(&mut self) -> libc::pid_t {
        self.wait_for_pid().expect("opener PID marker")
    }

    fn assert_gone(&mut self) {
        let pid = self.pid();
        assert!(wait_for_exit(pid), "opener {pid} or its group survived");
        self.checked = true;
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        if self.armed
            && !self.checked
            && let Some(pid) = self.wait_for_pid()
            && (!gone(pid) || !gone(-pid))
        {
            kill_group(pid);
            let reaped = wait_for_exit(pid);
            if !thread::panicking() {
                panic!("opener {pid} survived before cleanup (reaped: {reaped})");
            }
        }
    }
}

fn kill_group(pid: libc::pid_t) {
    // Each opener has its own group. The fallback also cleans up if detachment regresses.
    unsafe {
        if libc::kill(-pid, libc::SIGKILL) == -1 {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

fn wait_for_exit(pid: libc::pid_t) -> bool {
    let deadline = Instant::now() + EXIT_WAIT;
    while !gone(pid) || !gone(-pid) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
