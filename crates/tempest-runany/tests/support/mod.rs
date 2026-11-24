use std::{
    cell::Cell,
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
        let started = execute(&self.request(suggestion), &self.trust)?;
        self.pids.expect_process();
        Ok(started)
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
    printf 'group %s\n' "$$" > "$2"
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
            pids.expect_process();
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
    expected: Cell<usize>,
    checked: Cell<bool>,
}

#[derive(Debug)]
struct MarkedProcess {
    pid: libc::pid_t,
    group_leader: bool,
}

impl PidGuard {
    fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            expected: Cell::new(0),
            checked: Cell::new(false),
        }
    }

    pub fn expect_process(&self) {
        self.expected.set(self.expected.get() + 1);
        self.checked.set(false);
    }

    pub fn mark(&self) -> String {
        self.mark_process("group", "$$")
    }

    pub fn mark_pid(&self, expression: &str) -> String {
        self.mark_process("child", expression)
    }

    fn mark_process(&self, role: &str, expression: &str) -> String {
        let marker = shlex::try_quote(self.marker.to_str().unwrap()).unwrap();
        format!("printf '{role} %s\\n' \"{expression}\" >> {marker}")
    }

    fn markers(&self) -> Vec<MarkedProcess> {
        match fs::read_to_string(&self.marker) {
            Ok(text) => text
                .lines()
                .map(|line| {
                    let (role, pid) = line.split_once(' ').expect("fixture PID marker");
                    assert!(matches!(role, "group" | "child"), "invalid fixture role");
                    let pid = pid.parse().expect("numeric fixture PID");
                    assert!(pid > 1, "invalid fixture PID");
                    MarkedProcess {
                        pid,
                        group_leader: role == "group",
                    }
                })
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("read fixture PID marker: {error}"),
        }
    }

    fn wait_for_markers(&self) -> Vec<MarkedProcess> {
        let deadline = Instant::now() + WAIT;
        loop {
            let processes = self.markers();
            if processes.len() >= self.expected.get() || Instant::now() >= deadline {
                return processes;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_marker_count(&self, processes: &[MarkedProcess], expected: usize) {
        assert_eq!(
            processes.len(),
            expected,
            "expected {expected} fixture PID markers, saw {processes:?}"
        );
    }

    pub fn wait_for_pids(&self, expected: usize) -> Vec<libc::pid_t> {
        let processes = self.wait_for_markers();
        self.assert_marker_count(&processes, expected);
        processes.into_iter().map(|process| process.pid).collect()
    }

    pub fn assert_gone(&mut self, expected: usize) {
        let processes = self.wait_for_markers();
        self.assert_marker_count(&processes, expected);
        assert!(
            wait_for_exit(&processes),
            "fixture processes survived: {processes:?}"
        );
        self.checked.set(true);
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        if self.checked.get() {
            return;
        }
        let processes = self.wait_for_markers();
        let had_survivors = !groups_gone(&processes);
        if had_survivors {
            for pid in signal_targets(&processes) {
                sigkill(pid);
            }
            assert!(
                wait_for_exit(&processes),
                "fixture processes survived SIGKILL: {processes:?}"
            );
        }
        self.assert_marker_count(&processes, self.expected.get());
        assert!(
            !had_survivors || thread::panicking(),
            "fixture processes survived before cleanup: {processes:?}"
        );
    }
}

fn sigkill(pid: libc::pid_t) {
    if !gone(pid) {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

fn wait_for_exit(processes: &[MarkedProcess]) -> bool {
    let deadline = Instant::now() + WAIT;
    while !groups_gone(processes) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

fn signal_targets(processes: &[MarkedProcess]) -> impl Iterator<Item = libc::pid_t> {
    let groups = processes
        .iter()
        .filter(|process| process.group_leader)
        .map(|process| -process.pid);
    groups.chain(processes.iter().map(|process| process.pid))
}

fn groups_gone(processes: &[MarkedProcess]) -> bool {
    signal_targets(processes).all(gone)
}

#[test]
#[should_panic(expected = "expected 1 fixture PID markers")]
fn pid_guard_rejects_a_missing_marker() {
    let temp = tempfile::tempdir().unwrap();
    let guard = PidGuard::new(temp.path().join("missing.pid"));
    guard.expect_process();
}

#[test]
fn pid_guard_reports_a_process_still_present_after_sigkill_on_unwind() {
    const MARKER: &str = "TEMPEST_RUNANY_TEST_UNREAPED_PID_MARKER";
    const TEARDOWN_FAILED: i32 = 77;
    if let Some(marker) = std::env::var_os(MARKER) {
        // Use an exit code so the assertion during unwind cannot abort the parent harness.
        std::panic::set_hook(Box::new(|failure| {
            eprintln!("{failure}");
            std::process::exit(TEARDOWN_FAILED);
        }));
        let _ = std::panic::catch_unwind(|| {
            let guard = PidGuard::new(marker.into());
            guard.expect_process();
            std::panic::resume_unwind(Box::new(()));
        });
        return;
    }

    let test_binary = std::env::current_exe().unwrap();
    let mut fixture = Fixture::new();
    fixture.install_manager("exec /bin/sleep 60");
    let mut child = Command::new(fixture.bin.join("pnpm"))
        .current_dir(&fixture.member)
        .process_group(0)
        .spawn()
        .unwrap();
    fixture.pids.expect_process();
    let pid = child.id() as libc::pid_t;

    // Keep the killed child unreaped until after the guard's deadline.
    let output = Command::new(test_binary)
        .args([
            "--exact",
            "support::pid_guard_reports_a_process_still_present_after_sigkill_on_unwind",
            "--nocapture",
        ])
        .env(MARKER, &fixture.pids.marker)
        .output();
    sigkill(-pid);
    sigkill(pid);
    child.wait().unwrap();
    fixture.pids.assert_gone(1);

    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(TEARDOWN_FAILED));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fixture processes survived SIGKILL"),
        "{stderr}"
    );
}

fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
