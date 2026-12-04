use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use tempest_interpreter::Interpreter;
use tempest_process::find_executable;

use super::cli::{Cli, quote};
use crate::{Endpoint, InterpreterEnv};

pub const REMOTE_ROOT: &str = "/tempest-remote-root";
pub const WAIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Call {
    pub pid: libc::pid_t,
    pub argv: Vec<String>,
    pub target: String,
    pub token: String,
    pub cwd: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
}

pub struct FakeRemote {
    _remote_guard: RemoteGuard,
    pub cli: Cli,
}

impl FakeRemote {
    pub fn new(trusted: bool) -> Self {
        assert!(!Path::new(REMOTE_ROOT).exists());
        let cli = Cli::new(trusted);
        let guard = RemoteGuard(cli.path().into());
        let script = cli.path().join("fake_remote.py");
        // The warmed dispatcher and Python executable read these files as data.
        fs::write(&script, include_str!("fake_remote.py")).unwrap();
        fs::create_dir(cli.path().join("remote-tmp")).unwrap();
        fs::create_dir(cli.env().project_root.join("member")).unwrap();
        let python = find_executable(
            OsStr::new("python3"),
            &std::env::var_os("PATH").unwrap_or_default(),
        )
        .expect("python3 is required for fake remote tests");
        for tool in ["ssh", "node"] {
            cli.install(
                tool,
                &format!(
                    "exec {} {} {} {tool} \"$@\"",
                    quote(&python),
                    quote(&script),
                    quote(cli.path()),
                ),
            );
        }
        let fake = Self {
            _remote_guard: guard,
            cli,
        };
        fake.workload("exit 0");
        fake
    }

    pub fn env(&self) -> InterpreterEnv<'_> {
        self.cli.env()
    }

    pub fn interpreter(&self) -> Interpreter {
        Interpreter::Ssh {
            destination: Endpoint::parse("ssh://build@remote.invalid:2222").unwrap(),
            remote_root: REMOTE_ROOT.into(),
            node: "node".into(),
        }
    }

    pub fn workload(&self, body: &str) {
        fs::write(self.cli.path().join("workload"), body).unwrap();
    }

    pub fn ignore_kills(&self) {
        fs::write(self.cli.path().join("ignore-kills"), []).unwrap();
    }

    pub fn slow_start(&self) {
        fs::write(self.cli.path().join("slow-start"), []).unwrap();
    }

    pub fn release_start(&self) {
        fs::write(self.cli.path().join("release-start"), []).unwrap();
    }

    pub fn fail_kill(&self) {
        fs::write(self.cli.path().join("fail-kill"), []).unwrap();
    }

    pub fn use_real_node(&self) {
        let node = find_executable(
            OsStr::new("node"),
            &std::env::var_os("PATH").unwrap_or_default(),
        )
        .expect("real Node is required for remote cancellation tests");
        fs::write(
            self.cli.path().join("real-node"),
            node.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
    }

    pub fn protocol_file(&self, token: &str, extension: &str) -> PathBuf {
        self.cli
            .path()
            .join("remote-tmp")
            .join(format!("tempest-{token}.{extension}"))
    }

    pub fn supervisor_started(&self) -> bool {
        !recorded_pids(self.cli.path(), "supervisor-").is_empty()
    }

    pub fn launch_calls(&self) -> Vec<Call> {
        self.calls("launch-")
    }

    pub fn kill_calls(&self) -> Vec<Call> {
        self.calls("kill-")
    }

    fn calls(&self, prefix: &str) -> Vec<Call> {
        let mut calls: Vec<_> = files(self.cli.path(), prefix, "json")
            .map(|file| {
                let json: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
                let strings = |key: &str| {
                    json[key]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|value| value.as_str().unwrap().into())
                        .collect()
                };
                let string = |key: &str| json[key].as_str().unwrap().to_owned();
                Call {
                    pid: json["pid"].as_i64().unwrap().try_into().unwrap(),
                    argv: strings("argv"),
                    target: string("target"),
                    token: string("token"),
                    cwd: string("cwd").into(),
                    program: string("program"),
                    args: strings("args"),
                    environment: json["environment"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(key, value)| (key.clone(), value.as_str().unwrap().into()))
                        .collect(),
                }
            })
            .collect();
        calls.sort_by_key(|call| call.pid);
        calls
    }

    pub fn remote_pids(&self) -> Vec<libc::pid_t> {
        recorded_pids(self.cli.path(), "remote-")
    }

    pub fn grandchild_pids(&self) -> Vec<libc::pid_t> {
        recorded_pids(self.cli.path(), "grandchild-")
    }

    pub fn kill_remote_for_cleanup(&self) {
        for pid in self.remote_pids() {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
        self.assert_remote_gone(WAIT);
    }

    pub fn assert_remote_gone(&self, timeout: Duration) {
        wait_until(timeout, || self._remote_guard.active().is_empty());
    }
}

fn files<'a>(
    dir: &Path,
    prefix: &'a str,
    extension: &'a str,
) -> impl Iterator<Item = PathBuf> + 'a {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(move |path| {
            path.extension().is_some_and(|ext| ext == extension)
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(prefix)
        })
}

fn recorded_pids(dir: &Path, prefix: &str) -> Vec<libc::pid_t> {
    files(dir, prefix, "pid")
        .map(|file| {
            let pid = fs::read_to_string(file).unwrap().trim().parse().unwrap();
            assert!(pid > 1, "invalid fake PID");
            pid
        })
        .collect()
}

pub(crate) struct RemoteGuard(pub(crate) PathBuf);

impl RemoteGuard {
    fn active(&self) -> Vec<libc::pid_t> {
        let mut pids = recorded_pids(&self.0, "supervisor-");
        pids.extend(recorded_pids(&self.0, "remote-"));
        pids.extend(recorded_pids(&self.0, "grandchild-"));
        pids.retain(|&pid| !gone(pid) || !gone(-pid));
        pids
    }

    fn sweep(&self) -> Vec<libc::pid_t> {
        let id = self.0.file_name().unwrap().to_str().unwrap();
        let output = Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=", "-o", "command="])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let (pid, command) = line.trim_start().split_once(char::is_whitespace)?;
                (command.contains(id)
                    && (command.contains("fake_remote.py") || command.contains("# ")))
                .then(|| pid.parse().unwrap())
            })
            .collect()
    }
}

impl Drop for RemoteGuard {
    fn drop(&mut self) {
        let mut survivors = self.active();
        survivors.extend(self.sweep());
        survivors.sort_unstable();
        survivors.dedup();
        for &pid in &survivors {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
                libc::kill(pid, libc::SIGKILL);
            }
        }
        let stopped = poll_until(WAIT, || {
            survivors.iter().all(|&pid| gone(pid) && gone(-pid))
        });
        if !thread::panicking() {
            assert!(
                stopped,
                "fake remote did not stop within {WAIT:?}: {survivors:?}"
            );
            assert!(survivors.is_empty(), "fake remote survived: {survivors:?}");
        }
    }
}

pub fn gone(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

pub fn wait_until(timeout: Duration, predicate: impl FnMut() -> bool) {
    assert!(
        poll_until(timeout, predicate),
        "condition did not hold within {timeout:?}"
    );
}

fn poll_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while !predicate() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}
