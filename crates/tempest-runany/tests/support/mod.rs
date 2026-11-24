use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Event, ExitStatus, Running};
use tempest_project::TrustStore;
use tempest_runany::{
    Catalog, ExecuteError, ExecuteRequest, History, Query, Started, Suggestion, execute, suggest,
};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(8);

pub struct Fixture {
    pub pids: PidGuard,
    _temp: TempDir,
    pub project: PathBuf,
    pub member: PathBuf,
    pub bin: PathBuf,
    pub app_support: PathBuf,
    pub trust: TrustStore,
    pub history: History,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let project = base.join("project");
        let member = project.join("member");
        let bin = base.join("bin");
        let app_support = base.join("support");
        fs::create_dir_all(&member).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(project.join("package.json"), r#"{"workspaces":["member"]}"#).unwrap();
        fs::write(project.join("pnpm-lock.yaml"), "").unwrap();
        fs::write(
            member.join("package.json"),
            r#"{"name":"site","scripts":{"dev":"echo dev"}}"#,
        )
        .unwrap();
        let pids = PidGuard::new(base.join("pids"));
        let trust = TrustStore::load(&app_support);
        let history = History::open(&app_support, &project).unwrap();
        Self {
            pids,
            _temp: temp,
            project,
            member,
            bin,
            app_support,
            trust,
            history,
        }
    }

    pub fn approve(&mut self) {
        self.trust.trust(&self.project).unwrap();
    }

    pub fn install_manager(&self, body: &str) {
        let marker = self.pids.mark();
        let script = format!(
            r#"{marker}
printf '%s\n' "$@" > manager.argv
pwd -P > manager.cwd
printf '%s' "$PATH" > manager.path
{body}
"#
        );
        fs::write(self.bin.join("pnpm.body"), script).unwrap();
        fs::hard_link(dispatcher(), self.bin.join("pnpm")).unwrap();
    }

    pub fn suggestion(&self, line: &str) -> Suggestion {
        let catalog = Catalog::discover(&self.project).unwrap();
        suggest(&Query {
            line,
            catalog: &catalog,
            configurations: &[],
            history: &[],
            limit: 1,
        })
        .pop()
        .unwrap()
    }

    pub fn request<'a>(&'a self, suggestion: &'a Suggestion) -> ExecuteRequest<'a> {
        ExecuteRequest {
            project_root: &self.project,
            suggestion,
            path_env: self.bin.as_os_str(),
            history: Some(&self.history),
        }
    }

    pub fn run(&self, suggestion: &Suggestion) -> Result<Started, ExecuteError> {
        execute(&self.request(suggestion), &self.trust)
    }
}

pub fn until_exit(running: &Running) -> (Vec<u8>, Vec<u8>, ExitStatus) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let deadline = Instant::now() + WAIT;
    loop {
        match running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("expected process event")
        {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => return (stdout, stderr, status),
        }
    }
}

fn dispatcher() -> &'static Path {
    const SHIM: &str = r#"#!/bin/sh
if [ "$1" = --warm-dispatcher ]; then
    printf '%s\n' "$$" > "$2"
    exec /usr/bin/true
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
            let mut pids = PidGuard::new(dir.path().join("warm.pid"));
            let status = Command::new(&path)
                .arg("--warm-dispatcher")
                .arg(&pids.marker)
                .process_group(0)
                .status()
                .unwrap();
            assert!(status.success());
            pids.assert_gone(1);
            (dir, path)
        })
        .1
}

pub struct PidGuard {
    marker: PathBuf,
    checked: bool,
}

impl PidGuard {
    fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            checked: false,
        }
    }

    pub fn mark(&self) -> String {
        self.mark_pid("$$")
    }

    pub fn mark_pid(&self, expression: &str) -> String {
        let marker = shlex::try_quote(self.marker.to_str().unwrap()).unwrap();
        format!("printf '%s\\n' \"{expression}\" >> {marker}")
    }

    fn pids(&self) -> Vec<libc::pid_t> {
        match fs::read_to_string(&self.marker) {
            Ok(text) => text
                .lines()
                .map(|line| {
                    let pid = line.parse().expect("numeric fixture PID");
                    assert!(pid > 1, "invalid fixture PID");
                    pid
                })
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("read fixture PID marker: {error}"),
        }
    }

    pub fn wait_for_pids(&self, expected: usize) -> Vec<libc::pid_t> {
        let deadline = Instant::now() + WAIT;
        loop {
            let pids = self.pids();
            if pids.len() >= expected {
                assert_eq!(pids.len(), expected);
                return pids;
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected} fixture PIDs, saw {pids:?}"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn assert_gone(&mut self, expected: usize) {
        let pids = self.wait_for_pids(expected);
        assert!(wait_for_exit(&pids), "fixture processes survived: {pids:?}");
        self.checked = true;
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        if self.checked {
            return;
        }
        let pids = self.pids();
        let Some(&leader) = pids.first() else { return };
        if group_gone(&pids) {
            return;
        }
        // The first PID is the process group leader. Also kill any recorded survivor directly.
        unsafe {
            if !gone(-leader) {
                libc::kill(-leader, libc::SIGKILL);
            }
            for &pid in &pids {
                if !gone(pid) {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        let reaped = wait_for_exit(&pids);
        if !thread::panicking() {
            panic!("fixture processes survived before cleanup: {pids:?} (reaped: {reaped})");
        }
    }
}

fn wait_for_exit(pids: &[libc::pid_t]) -> bool {
    let deadline = Instant::now() + WAIT;
    while !group_gone(pids) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

fn group_gone(pids: &[libc::pid_t]) -> bool {
    pids.first().is_none_or(|&leader| gone(-leader)) && pids.iter().copied().all(gone)
}

fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
