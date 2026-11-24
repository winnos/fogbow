use std::{
    cell::RefCell,
    fs, io,
    io::Write as _,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use tempest_project::TrustStore;
use tempfile::TempDir;

use crate::AuditRequest;

pub(super) const NPM_CLEAN: &str = include_str!("../../../../fixtures/audit/npm/clean.json");
pub(super) const NPM_FINDINGS: &str = include_str!("../../../../fixtures/audit/npm/findings.json");
pub(super) const NPM_ERROR: &str = include_str!("../../../../fixtures/audit/npm/error.json");
pub(super) const NPM_MALFORMED: &str =
    include_str!("../../../../fixtures/audit/npm/malformed.json");
pub(super) const PNPM_WORKSPACE: &str =
    include_str!("../../../../fixtures/audit/pnpm/workspace.json");
pub(super) const CLASSIC_FINDINGS: &str =
    include_str!("../../../../fixtures/audit/yarn-classic/findings.jsonl");
pub(super) const BERRY_FINDINGS: &str =
    include_str!("../../../../fixtures/audit/yarn-berry/findings.jsonl");
pub(super) const BERRY_GRAPH: &str =
    include_str!("../../../../fixtures/audit/yarn-berry/info.jsonl");

pub(super) struct Sandbox {
    // Arm cleanup before entering production code and keep the marker until
    // after the cleanup guard drops.
    pub(super) children: ChildGuard,
    _temp: TempDir,
    pub(super) root: PathBuf,
    pub(super) package: PathBuf,
    pub(super) trust: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Sandbox {
    pub(super) fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("tempest-audit-fake-")
            .tempdir()
            .unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let root = dir.join("test project");
        let package = root.join("packages/app");
        let bin = dir.join("bin");
        let trust = dir.join("trust");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir(&bin).unwrap();
        let log = dir.join("calls");
        let children = ChildGuard::new(dir.join("pids"));
        Self {
            children,
            _temp: temp,
            root,
            package,
            trust,
            bin,
            log,
        }
    }

    pub(super) fn approve(&self) {
        TrustStore::load(&self.trust).trust(&self.root).unwrap();
    }

    pub(super) fn manifest(&self, contents: &str) {
        fs::write(self.package.join("package.json"), contents).unwrap();
    }

    pub(super) fn request(&self) -> AuditRequest<'_> {
        AuditRequest {
            project_root: &self.root,
            package_dir: &self.package,
            trust_directory: &self.trust,
            path_env: self.bin.as_os_str(),
        }
    }

    pub(super) fn stub(&self, name: &str, body: &str) {
        let program = self.bin.join(name);
        let pids = quote(self.children.marker.to_str().unwrap());
        let log = quote(self.log.to_str().unwrap());
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$$\" >> {pids}\nprintf '%s' \"$PWD\" >> {log}\nprintf '|%s' \"$@\" >> {log}\nprintf '\\n' >> {log}\n{body}\n"
            ),
        ).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    }

    pub(super) fn calls(&self) -> Vec<String> {
        read_marker(&self.log).lines().map(str::to_owned).collect()
    }

    pub(super) fn call(&self, args: &[&str]) -> String {
        format!("{}|{}", self.package.display(), args.join("|"))
    }
}

pub(super) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub(super) fn reply(stdout: &str, code: i32) -> String {
    format!("printf '%s' {}\nexit {code}", quote(stdout))
}

pub(super) struct ChildGuard {
    pub(super) marker: PathBuf,
    checked: RefCell<Vec<libc::pid_t>>,
}

impl ChildGuard {
    fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            checked: RefCell::new(Vec::new()),
        }
    }

    pub(super) fn pids(&self) -> Vec<libc::pid_t> {
        let (pids, malformed) = self.read_pids().unwrap();
        assert!(!malformed, "fake package-manager PID marker is malformed");
        pids
    }

    fn read_pids(&self) -> io::Result<(Vec<libc::pid_t>, bool)> {
        let contents = match fs::read_to_string(&self.marker) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let mut pids = Vec::new();
        let mut malformed = false;
        for line in contents.lines() {
            match line.parse::<libc::pid_t>() {
                Ok(pid) if pid > 1 => pids.push(pid),
                _ => malformed = true,
            }
        }
        Ok((pids, malformed))
    }

    pub(super) fn assert_gone(&self) {
        for pid in self.pids() {
            if !self.checked.borrow().contains(&pid) {
                assert!(
                    wait_for_exit(pid),
                    "fake package-manager process {pid} survived"
                );
                self.checked.borrow_mut().push(pid);
            }
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let (pids, malformed) = match self.read_pids() {
            Ok(result) => result,
            Err(error) => {
                report_cleanup_failure(&format!(
                    "could not read {}: {error}",
                    self.marker.display()
                ));
                return;
            }
        };
        let mut survivors = Vec::new();
        for pid in pids {
            if !self.checked.get_mut().contains(&pid) && !wait_for_exit(pid) {
                // A failure or panic still cleans up the process before the
                // sandbox and its PID record are removed.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                survivors.push((pid, wait_for_exit(pid)));
            }
        }
        if malformed || !survivors.is_empty() {
            report_cleanup_failure(&format!(
                "fake package-manager PID marker malformed: {malformed}, survivors (PID, exited after SIGKILL): {survivors:?}"
            ));
        }
    }
}

fn report_cleanup_failure(message: &str) {
    if thread::panicking() {
        let _ = writeln!(io::stderr().lock(), "{message}");
    } else {
        panic!("{message}");
    }
}

fn wait_for_exit(pid: libc::pid_t) -> bool {
    let started = Instant::now();
    loop {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        if started.elapsed() >= Duration::from_secs(2) {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn read_marker(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("could not read marker {}: {error}", path.display()),
    }
}
