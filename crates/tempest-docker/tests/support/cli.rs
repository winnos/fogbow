use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::os::unix::{fs::PermissionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use crate::DockerEnv;
use tempest_project::TrustStore;
use tempfile::TempDir;

pub struct Cli {
    pub children: Children,
    bin: PathBuf,
    project: PathBuf,
    config: PathBuf,
    trust: TrustStore,
    _directory: TempDir,
}

impl Cli {
    pub fn new(trusted: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let bin = directory.path().join("bin");
        let project = directory.path().join("project");
        let config = directory.path().join("config");
        for path in [&bin, &project, &config] {
            fs::create_dir(path).unwrap();
        }
        let mut trust = TrustStore::load(directory.path().join("trust"));
        if trusted {
            trust.trust(&project).unwrap();
        }
        let children = Children::new(directory.path().join("pids"));
        Self {
            children,
            bin,
            project,
            config,
            trust,
            _directory: directory,
        }
    }

    pub fn env(&self) -> DockerEnv<'_> {
        DockerEnv {
            project_root: &self.project,
            trust: &self.trust,
            path_env: self.bin.as_os_str(),
            config_dir: &self.config,
        }
    }

    pub fn path(&self) -> &Path {
        self._directory.path()
    }

    pub fn install(&self, tool: &str, body: &str) {
        let executable = self.bin.join(tool);
        let mut script = format!(
            "printf '%s\\n' \"$$\" >> {}\n",
            quote(&self.children.marker)
        );
        let location = format!("{}/", self.path().display());
        let location = quoted(&location);
        writeln!(script, "printf '%s\\n' \"$@\" > {location}\"$$\".args").unwrap();
        writeln!(
            script,
            "{{\n  pwd -P\n  printf '%s\\n' \"${{DOCKER_CONFIG-unset}}\" \"${{PATH-unset}}\""
        )
        .unwrap();
        for key in [
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
            "DOCKER_API_VERSION",
        ] {
            writeln!(script, "  printf '%s\\n' \"${{{key}-unset}}\"").unwrap();
        }
        writeln!(script, "}} > {location}\"$$\".env\n{body}").unwrap();
        fs::write(self.bin.join(format!("{tool}.body")), script).unwrap();
        fs::hard_link(warm_dispatcher(), executable).unwrap();
    }

    pub fn args(&self, pid: libc::pid_t) -> Vec<String> {
        self.read_lines(pid, "args")
    }

    pub fn environment(&self, pid: libc::pid_t) -> Vec<String> {
        self.read_lines(pid, "env")
    }

    fn read_lines(&self, pid: libc::pid_t, extension: &str) -> Vec<String> {
        fs::read_to_string(self.path().join(format!("{pid}.{extension}")))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

pub fn quote(path: &Path) -> String {
    quoted(path.to_str().unwrap())
}

pub fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn dial_stdio(replies: &[(&str, &str)]) -> String {
    dial_stdio_cases(&[replies])
}

pub fn dial_stdio_cases(cases: &[&[(&str, &str)]]) -> String {
    let mut script = String::from(
        "cr=$(printf '\\r')\nread_request() {\n  IFS= read -r request || exit 90\n  while IFS= read -r line; do\n    [ \"$line\" = \"$cr\" ] && return\n  done\n  exit 91\n}\n",
    );
    script.push_str("read_request\ncase \"$request\" in\n");
    for replies in cases {
        let (first, rest) = replies.split_first().unwrap();
        writeln!(
            script,
            "  {}\"$cr\")\n    printf '%s' {}",
            quoted(first.0),
            quoted(first.1)
        )
        .unwrap();
        for (request, response) in rest {
            writeln!(script, "    read_request\n    [ \"$request\" = {}\"$cr\" ] || {{ printf 'unexpected request: %s\\n' \"$request\" >&2; exit 92; }}\n    printf '%s' {}", quoted(request), quoted(response)).unwrap();
        }
        script.push_str("    ;;\n");
    }
    script.push_str("  *) printf 'unexpected request: %s\\n' \"$request\" >&2; exit 92;;\nesac\nexec /bin/cat >/dev/null\n");
    script
}

/// Like `dial_stdio`, but the fixture shell stays alive as the tunnel leader after its replies.
#[cfg(target_os = "macos")]
pub fn dial_stdio_kept_alive(replies: &[(&str, &str)]) -> String {
    let script = dial_stdio(replies);
    let script = script
        .strip_suffix("exec /bin/cat >/dev/null\n")
        .expect("dial_stdio ends by exec'ing cat");
    format!("{script}/bin/cat >/dev/null\n")
}

fn warm_dispatcher() -> &'static Path {
    static DISPATCHER: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &DISPATCHER.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dispatcher");
        fs::write(&path, "#!/bin/sh\nif [ \"$1\" = --warm-dispatcher ]; then\n  printf '%s\\n' \"$$\" >> \"$2\"\n  exit 0\nfi\nexec /bin/sh \"$0.body\" \"$@\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
        let children = Children::new(dir.path().join("warm-pid"));
        children.expect_spawns(1);
        let status = Command::new(&path).arg("--warm-dispatcher").arg(&children.marker).process_group(0).status().unwrap();
        assert!(status.success());
        assert_eq!(children.pids().len(), 1);
        children.assert_gone();
        (dir, path)
    }).1
}

pub struct Children {
    pub marker: PathBuf,
    expected: Cell<usize>,
    checked: RefCell<Vec<libc::pid_t>>,
}

impl Children {
    pub fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            expected: Cell::new(0),
            checked: RefCell::new(Vec::new()),
        }
    }

    pub fn expect_spawns(&self, count: usize) {
        self.expected.set(count);
    }

    pub fn pids(&self) -> Vec<libc::pid_t> {
        let pids = self.wait_for_markers();
        self.assert_markers(pids.len());
        pids
    }

    fn wait_for_markers(&self) -> Vec<libc::pid_t> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let pids = read_pids(&self.marker);
            if pids.len() >= self.expected.get() || Instant::now() >= deadline {
                return pids;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_markers(&self, actual: usize) {
        let expected = self.expected.get();
        assert!(
            actual >= expected,
            "fixture expected {expected} PID markers, saw {actual} after 5 s"
        );
    }

    pub fn assert_gone(&self) {
        for pid in self.pids() {
            self.assert_pid_gone(pid);
        }
    }

    pub fn assert_pid_gone(&self, pid: libc::pid_t) {
        self.assert_pid_gone_within(pid, Duration::from_secs(2));
    }

    pub fn assert_pid_gone_within(&self, pid: libc::pid_t, timeout: Duration) {
        if !self.checked.borrow().contains(&pid) {
            let deadline = Instant::now() + timeout;
            while !gone(pid) || !gone(-pid) {
                assert!(
                    Instant::now() < deadline,
                    "child {pid} or its process group survived"
                );
                thread::sleep(Duration::from_millis(5));
            }
            self.checked.borrow_mut().push(pid);
        }
    }
}

impl Drop for Children {
    fn drop(&mut self) {
        let mut survivors = Vec::new();
        let pids = self.wait_for_markers();
        for &pid in &pids {
            if !self.checked.get_mut().contains(&pid) && (!gone(pid) || !gone(-pid)) {
                // The PID is written by the child after it enters its own process group.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    libc::kill(pid, libc::SIGKILL);
                }
                survivors.push(pid);
            }
        }
        for &pid in &survivors {
            self.assert_pid_gone(pid);
        }
        if !thread::panicking() {
            self.assert_markers(pids.len());
            assert!(
                survivors.is_empty(),
                "fixture children survived: {survivors:?}"
            );
        }
    }
}

fn read_pids(path: &Path) -> Vec<libc::pid_t> {
    match fs::read_to_string(path) {
        Ok(output) => output
            .lines()
            .map(|line| {
                let pid = line.parse::<libc::pid_t>().unwrap();
                assert!(pid > 1, "invalid fixture PID");
                pid
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("read fixture PIDs: {error}"),
    }
}

fn gone(pid: libc::pid_t) -> bool {
    // Signal zero asks the kernel whether the given PID or group exists.
    (unsafe { libc::kill(pid, 0) == -1 })
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
