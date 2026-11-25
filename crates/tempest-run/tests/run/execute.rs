use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Event, ExitStatus, Running, find_executable};
use tempest_project::TrustStore;
use tempest_run::{PackageManager, RunError, RunRequest, run_script, run_script_with_env};

struct Fixture {
    temp: tempfile::TempDir,
    bin: PathBuf,
    project: PathBuf,
    package: PathBuf,
    path: OsString,
    trust: TrustStore,
}

impl Fixture {
    fn new(manifest: &str) -> Self {
        let temp = tempfile::Builder::new()
            .prefix("Tempest scripts ")
            .tempdir()
            .unwrap();
        let root = temp.path().canonicalize().unwrap();
        let bin = root.join("bin");
        let project = root.join("project");
        let package = project.join("member");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        fs::create_dir(root.join("logs")).unwrap();
        fs::create_dir(root.join("cache")).unwrap();
        fs::write(root.join("user.npmrc"), "").unwrap();
        fs::write(root.join("global.npmrc"), "").unwrap();
        fs::write(package.join("package.json"), manifest).unwrap();
        let host_path = env::var_os("PATH").expect("PATH with npm and Node");
        for (name, target) in [("npm", "real-npm"), ("node", "node")] {
            let executable = find_executable(OsStr::new(name), &host_path)
                .unwrap_or_else(|| panic!("{name} must be installed on PATH"));
            symlink(executable, bin.join(target)).unwrap();
        }
        let path =
            env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
        let trust = TrustStore::load(root.join("support"));
        let fixture = Self {
            temp,
            bin,
            project,
            package,
            path,
            trust,
        };
        fixture.expose_manager("npm");
        fixture
    }

    fn expose_manager(&self, name: &str) {
        let launcher = self.bin.join(name);
        // Record the exact invocation and forward it to the installed npm.
        fs::write(
            &launcher,
            r#"#!/bin/sh
set -eu
bin=${0%/*}
root=${bin%/*}
printf '%s\n' "${0##*/}" "$@" > manager.argv
pwd -P > manager.cwd
printf '%s' "$PATH" > manager.path
exec /usr/bin/env -i "PATH=$PATH" "HOME=$root/home" \
    "npm_config_userconfig=$root/user.npmrc" "npm_config_globalconfig=$root/global.npmrc" \
    "npm_config_cache=$root/cache" "npm_config_logs_dir=$root/logs" \
    npm_config_update_notifier=false npm_config_offline=true \
    "$bin/real-npm" "$@"
"#,
        )
        .unwrap();
        fs::set_permissions(launcher, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn approve(&mut self) {
        self.trust.trust(&self.project).unwrap();
    }

    fn request<'a>(&'a self, script: &'a str) -> RunRequest<'a> {
        RunRequest {
            project_root: &self.project,
            package_dir: &self.package,
            script,
            path_env: &self.path,
        }
    }
}

fn until_exit(running: &Running) -> (Vec<u8>, Vec<u8>, ExitStatus) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("expected npm event")
        {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => return (stdout, stderr, status),
        }
    }
}

#[test]
fn streams_real_npm_output_and_returns_its_script_exit_code() {
    let mut fixture = Fixture::new(r#"{"scripts":{"build":"echo out && echo err >&2 && exit 3"}}"#);
    fixture.approve();
    let running = run_script(&fixture.request("build"), &fixture.trust).unwrap();
    let (stdout, stderr, status) = until_exit(&running);
    assert!(
        stdout
            .split(|&byte| byte == b'\n')
            .any(|line| line == b"out")
    );
    assert_eq!(stderr, b"err\n");
    assert_eq!(status, ExitStatus::Code(3));
}

#[test]
fn resolves_the_detected_manager_and_passes_argv_cwd_and_path() {
    let mut fixture = Fixture::new(r#"{"scripts":{"build":"echo ran"}}"#);
    fixture.approve();
    fs::write(fixture.project.join("pnpm-lock.yaml"), "").unwrap();
    // Use the real npm lifecycle runner under the selected name, so this
    // routing check also runs on machines with only npm installed.
    fixture.expose_manager("pnpm");
    let running = run_script(&fixture.request("build"), &fixture.trust).unwrap();
    let (stdout, _, status) = until_exit(&running);
    assert_eq!(status, ExitStatus::Code(0));
    assert!(
        stdout
            .split(|&byte| byte == b'\n')
            .any(|line| line == b"ran")
    );
    assert_eq!(
        fs::read(fixture.package.join("manager.argv")).unwrap(),
        b"pnpm\nrun\nbuild\n"
    );
    let cwd = fs::read_to_string(fixture.package.join("manager.cwd")).unwrap();
    assert_eq!(Path::new(cwd.strip_suffix('\n').unwrap()), fixture.package);
    let path = fs::read(fixture.package.join("manager.path")).unwrap();
    assert_eq!(path, fixture.path.as_encoded_bytes());
}

#[test]
fn resolves_relative_manager_path_entries_from_the_package_directory() {
    let mut fixture = Fixture::new(r#"{"scripts":{"build":"echo ran"}}"#);
    fixture.approve();
    fixture.path = env::join_paths(["../../bin", "/usr/bin", "/bin"]).unwrap();
    let running = run_script(&fixture.request("build"), &fixture.trust).unwrap();
    let (stdout, _, status) = until_exit(&running);
    assert_eq!(status, ExitStatus::Code(0));
    assert!(
        stdout
            .split(|&byte| byte == b'\n')
            .any(|line| line == b"ran")
    );
    assert_eq!(
        fs::read(fixture.package.join("manager.path")).unwrap(),
        fixture.path.as_encoded_bytes()
    );
}

#[test]
fn rejects_untrusted_projects_before_resolving_or_launching_the_manager() {
    let fixture = Fixture::new(r#"{"scripts":{"build":"touch script.ran"}}"#);
    let result = run_script(&fixture.request("build"), &fixture.trust);
    if let Ok(running) = &result {
        until_exit(running);
    }
    assert!(!fixture.package.join("manager.argv").exists());
    assert!(!fixture.package.join("script.ran").exists());
    assert!(matches!(result, Err(RunError::Untrusted)));
    assert!(matches!(
        run_script(&fixture.request("missing"), &fixture.trust),
        Err(RunError::Untrusted)
    ));
}

#[test]
fn refuses_to_spawn_after_trust_is_revoked_on_disk() {
    let mut fixture = Fixture::new(r#"{"scripts":{"build":"touch script.ran"}}"#);
    fixture.approve();
    fs::write(fixture.trust.directory().join("trust.json"), "[]").unwrap();
    assert!(fixture.trust.is_trusted(&fixture.project));
    assert!(matches!(
        run_script(&fixture.request("build"), &fixture.trust),
        Err(RunError::Untrusted)
    ));
    assert!(!fixture.package.join("manager.argv").exists());
}

#[test]
fn matches_trust_and_containment_through_a_symlinked_root() {
    let mut fixture = Fixture::new(r#"{"scripts":{"build":"echo ran"}}"#);
    fixture.approve();
    let alias = fixture.temp.path().join("linked");
    symlink(&fixture.project, &alias).unwrap();
    let package = alias.join("member");
    let request = RunRequest {
        project_root: &alias,
        package_dir: &package,
        ..fixture.request("build")
    };
    let running = run_script(&request, &fixture.trust).unwrap();
    assert_eq!(until_exit(&running).2, ExitStatus::Code(0));
}

#[test]
fn refuses_missing_unsafe_or_outside_scripts_and_reports_a_missing_manager() {
    let mut fixture =
        Fixture::new(r#"{"scripts":{"build":"exit 0","--help":"exit 0","numeric":3}}"#);
    fixture.approve();
    for script in ["absent", "--help", "", "numeric"] {
        assert!(matches!(
            run_script(&fixture.request(script), &fixture.trust),
            Err(RunError::UnknownScript)
        ));
    }
    let outside = fixture.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::copy(
        fixture.package.join("package.json"),
        outside.join("package.json"),
    )
    .unwrap();
    let linked = fixture.project.join("escape");
    symlink(outside, &linked).unwrap();
    let request = RunRequest {
        package_dir: &linked,
        ..fixture.request("build")
    };
    assert!(matches!(
        run_script(&request, &fixture.trust),
        Err(RunError::UnknownScript)
    ));

    let empty_path = fixture.temp.path().join("empty-bin");
    fs::create_dir(&empty_path).unwrap();
    let request = RunRequest {
        path_env: empty_path.as_os_str(),
        ..fixture.request("build")
    };
    assert!(matches!(
        run_script(&request, &fixture.trust),
        Err(RunError::ManagerNotFound(PackageManager::Npm))
    ));
    assert!(!fixture.package.join("manager.argv").exists());
}

#[test]
fn killing_real_npm_also_removes_the_scripts_descendant() {
    let mut fixture =
        Fixture::new(r#"{"scripts":{"build":"sleep 60 & echo $! > child.pid; wait"}}"#);
    fixture.approve();
    let running = run_script(&fixture.request("build"), &fixture.trust).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut descendant = loop {
        if let Some(pid) = fs::read_to_string(fixture.package.join("child.pid"))
            .ok()
            .and_then(|text| text.trim().parse::<libc::pid_t>().ok())
            .filter(|&pid| pid > 0)
        {
            break Descendant(Some(pid));
        }
        assert!(
            Instant::now() < deadline,
            "npm script did not publish its PID"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(running.killer().kill());
    assert_ne!(until_exit(&running).2, ExitStatus::Code(0));
    let pid = descendant.0.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            descendant.0 = None;
            break;
        }
        assert!(
            Instant::now() < deadline,
            "npm script descendant {pid} survived"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

struct Descendant(Option<libc::pid_t>);

impl Drop for Descendant {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

struct EnvRunFixture {
    fixture: Fixture,
}

impl EnvRunFixture {
    fn new(body: &str) -> Self {
        let fixture = Fixture::new(r#"{"scripts":{"build":"exit 0"}}"#);
        let launcher = fixture.bin.join("npm");
        fs::write(
            &launcher,
            format!("#!/bin/sh\nprintf '%s\\n' \"$$\" > manager.pid\n{body}\n"),
        )
        .unwrap();
        Self { fixture }
    }

    fn start(&self, env: &[(OsString, OsString)]) -> Result<Running, RunError> {
        run_script_with_env(&self.fixture.request("build"), env, &self.fixture.trust)
    }

    fn pids(&self) -> Vec<libc::pid_t> {
        ["manager.pid", "child.pid"]
            .into_iter()
            .filter_map(|name| fs::read_to_string(self.fixture.package.join(name)).ok())
            .map(|data| data.trim_end().parse().unwrap())
            .filter(|&pid| pid > 1)
            .collect()
    }

    fn assert_gone(&self, expected: usize) {
        let pids = self.pids();
        assert_eq!(pids.len(), expected);
        let deadline = Instant::now() + Duration::from_secs(5);
        for pid in pids.iter().copied().chain(pids.first().map(|pid| -pid)) {
            while unsafe { libc::kill(pid, 0) } == 0
                || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                assert!(Instant::now() < deadline, "fixture PID {pid} survived");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Drop for EnvRunFixture {
    fn drop(&mut self) {
        if thread::panicking() {
            let pids = self.pids();
            for pid in pids.iter().copied().chain(pids.first().map(|pid| -pid)) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

#[test]
fn run_script_with_env_sets_the_variable_for_the_script() {
    let mut f = EnvRunFixture::new(r#"printf '%s' "$FORCE_COLOR""#);
    f.fixture.approve();
    let run = f.start(&[("FORCE_COLOR".into(), "1".into())]).unwrap();
    assert_eq!(
        until_exit(&run),
        (b"1".to_vec(), vec![], ExitStatus::Code(0))
    );
    f.assert_gone(1);
}

#[test]
fn extra_environment_cannot_replace_the_request_path() {
    let mut f = EnvRunFixture::new(r#"printf '%s' "$PATH""#);
    f.fixture.approve();
    let run = f.start(&[("PATH".into(), "/missing".into())]).unwrap();
    let (stdout, _, status) = until_exit(&run);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(stdout, f.fixture.path.as_encoded_bytes());
    f.assert_gone(1);
}

#[test]
fn run_script_with_env_is_refused_in_an_untrusted_project() {
    let f = EnvRunFixture::new("exit 0");
    let run = f.start(&[("FORCE_COLOR".into(), "1".into())]);
    if let Ok(running) = &run {
        until_exit(running);
    }
    f.assert_gone(0);
    assert!(matches!(run, Err(RunError::Untrusted)));
}

#[test]
fn dropping_an_env_run_kills_the_script_group() {
    let mut f = EnvRunFixture::new(
        r#"trap 'wait "$child"; exit 143' TERM
/bin/sleep 60 &
child=$!
printf '%s\n' "$child" > child.pid
wait "$child""#,
    );
    f.fixture.approve();
    let running = f.start(&[("FORCE_COLOR".into(), "1".into())]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while f.pids().len() < 2 {
        assert!(Instant::now() < deadline, "missing fixture PIDs");
        thread::sleep(Duration::from_millis(5));
    }
    drop(running);
    f.assert_gone(2);
}
