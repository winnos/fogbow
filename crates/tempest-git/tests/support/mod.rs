use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::Write as _,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use tempest_git::{Cancel, Repository, discover};
use tempest_process::find_executable;
use tempest_project::TrustStore;

pub struct Fixture {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    pub settings: PathBuf,
    pub marker: PathBuf,
    pub path_env: OsString,
    git: PathBuf,
}

pub enum RemoteUrl {
    File,
    Path,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        let config = base.join("gitconfig");
        let settings = base.join("settings");
        let marker = base.join("git-started");
        let bin = base.join("bin");
        let real_path_env = env::var_os("PATH").unwrap();
        let git = find_executable(OsStr::new("git"), &real_path_env).unwrap();
        fs::create_dir(&root).unwrap();
        fs::create_dir(&home).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(&config, []).unwrap();
        let path_env =
            env::join_paths(std::iter::once(bin.clone()).chain(env::split_paths(&real_path_env)))
                .unwrap();
        let fixture = Self {
            _temp: temp,
            root,
            home,
            config,
            settings,
            marker,
            path_env,
            git,
        };
        // Integration tests link the normal library. This launcher records the
        // spawn, isolates Git's own config, then executes the real CLI.
        install_script(
            &bin.join("git"),
            &format!(
                ": > {}\nexport HOME={} GIT_CONFIG_GLOBAL={} GIT_CONFIG_NOSYSTEM=1\nexec {} \"$@\"",
                quote(&fixture.marker),
                quote(&fixture.home),
                quote(&fixture.config),
                quote(&fixture.git),
            ),
        );
        fixture.git(&["init", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Tempest Test"),
            ("user.email", "tempest@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            fixture.git(&["config", key, value]);
        }
        fixture
    }

    pub fn git(&self, args: &[impl AsRef<OsStr>]) -> Vec<u8> {
        let output = self.git_output(args);
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    pub fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", message]);
    }

    pub fn commit_file(&self, path: &str, text: &str, message: &str) -> String {
        fs::write(self.root.join(path), text).unwrap();
        self.commit_all(message);
        self.git_text(&["rev-parse", "HEAD"])
    }

    pub fn git_text(&self, args: &[&str]) -> String {
        String::from_utf8(self.git(args)).unwrap().trim_end().into()
    }

    pub fn bare_remote(&self, name: &str, url: RemoteUrl) -> PathBuf {
        let bare = tempfile::tempdir_in(self.root.parent().unwrap())
            .unwrap()
            .keep();
        let path = bare.to_str().unwrap();
        self.git(&["init", "--bare", "-b", "main", path]);
        self.git(&["-C", path, "config", "receive.autogc", "false"]);
        self.git(&["-C", path, "config", "gc.auto", "0"]);
        self.git(&["config", "gc.auto", "0"]);
        self.git(&["config", "maintenance.auto", "false"]);
        let url = match url {
            RemoteUrl::File => format!("file://{path}"),
            RemoteUrl::Path => path.to_owned(),
        };
        self.git(&["remote", "add", name, &url]);
        bare
    }

    pub fn remote_commit(&self, bare: &Path, branch: &str, file: &str, content: &str) -> String {
        let clone = tempfile::tempdir_in(self.root.parent().unwrap()).unwrap();
        let path = clone.path().to_str().unwrap();
        self.git(&[
            "clone",
            "-c",
            "user.name=Tempest Test",
            "-c",
            "user.email=tempest@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
            "-b",
            branch,
            bare.to_str().unwrap(),
            path,
        ]);
        fs::write(clone.path().join(file), content).unwrap();
        self.git(&["-C", path, "add", "--", file]);
        self.git(&["-C", path, "commit", "-m", "remote change"]);
        self.git(&[
            "-C",
            path,
            "push",
            "origin",
            &format!("refs/heads/{branch}"),
        ]);
        String::from_utf8(self.git(&["-C", path, "rev-parse", "HEAD"]))
            .unwrap()
            .trim_end()
            .to_owned()
    }

    pub fn commit_at(&self, message: &str, unix_time: i64) {
        self.git(&["add", "-A"]);
        let timestamp = format!("@{unix_time} +0000");
        let mut command = self.git_command();
        command
            .env("GIT_AUTHOR_DATE", &timestamp)
            .env("GIT_COMMITTER_DATE", &timestamp)
            .args(["commit", "-m", message]);
        let output = fixture_output(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    pub fn hook(&self, name: &str, body: &str) {
        install_script(&self.root.join(".git/hooks").join(name), body);
    }

    pub fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.root.parent().unwrap().join("bin").join(name);
        install_script(&path, body);
        path
    }

    pub fn git_output(&self, args: &[impl AsRef<OsStr>]) -> Output {
        fixture_output(self.git_command().args(args))
    }

    fn git_command(&self) -> Command {
        let mut command = Command::new(&self.git);
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(&self.root)
            .envs(self.environment())
            .env("LC_ALL", "C");
        command
    }

    pub fn environment(&self) -> [(OsString, OsString); 3] {
        [
            ("HOME".into(), self.home.as_os_str().to_owned()),
            (
                "GIT_CONFIG_GLOBAL".into(),
                self.config.as_os_str().to_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ]
    }

    pub fn trust(&self, folder: &Path) -> TrustStore {
        let mut store = TrustStore::load(&self.settings);
        store.trust(folder).unwrap();
        store
    }

    pub fn open(&self, folder: &Path) -> Repository {
        Repository::open(
            discover(folder).unwrap(),
            folder,
            &self.trust(folder),
            &self.path_env,
        )
        .unwrap()
    }
}

fn fixture_output(command: &mut Command) -> Output {
    // File output lets us reap the leader even if a descendant inherits its output.
    let stdout = tempfile::NamedTempFile::new().unwrap();
    let stderr = tempfile::NamedTempFile::new().unwrap();
    let child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(stdout.reopen().unwrap())
        .stderr(stderr.reopen().unwrap())
        .spawn()
        .unwrap();
    let mut group = FixtureGroup(child);
    let status = group.0.wait().unwrap();
    drop(group);
    Output {
        status,
        stdout: fs::read(stdout.path()).unwrap(),
        stderr: fs::read(stderr.path()).unwrap(),
    }
}

struct FixtureGroup(Child);

impl Drop for FixtureGroup {
    fn drop(&mut self) {
        let pgid = self.0.id() as libc::pid_t;
        if self.0.try_wait().is_ok_and(|status| status.is_some()) && wait_for_exit(-pgid, || {}) {
            return;
        }
        terminate_survivor(-pgid, "Git fixture process group", || {
            let _ = self.0.try_wait();
        });
    }
}

fn process_gone(target: libc::pid_t) -> bool {
    // SAFETY: signal zero probes the fixture's PID or process group.
    (unsafe { libc::kill(target, 0) }) == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn wait_for_exit(target: libc::pid_t, mut reap: impl FnMut()) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        reap();
        if process_gone(target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn terminate_survivor(target: libc::pid_t, name: &str, reap: impl FnMut()) {
    if process_gone(target) {
        return;
    }
    // SAFETY: the target identifies a fixture-owned child or process group.
    unsafe { libc::kill(target, libc::SIGKILL) };
    let exited = wait_for_exit(target, reap);
    let id = target.abs();
    let message = format!("{name} {id} survived teardown (exited after SIGKILL: {exited})");
    if thread::panicking() {
        let _ = writeln!(io::stderr().lock(), "{message}");
    } else {
        panic!("{message}");
    }
}

/// Install `body` as an executable shell script at `path`. The file is a hard
/// link to one shared, already executed dispatcher that runs `body` with `/bin/sh`.
pub fn install_script(path: &Path, body: &str) {
    let mut body_path = path.as_os_str().to_owned();
    body_path.push(".body");
    fs::write(body_path, format!("{body}\n")).unwrap();
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => panic!("{error}"),
    }
    fs::hard_link(warm_dispatcher(), path).unwrap();
}

/// macOS assesses an executable file the first time it is executed, which can
/// take seconds under load and would consume a timed call's deadline before a
/// hook or the Git launcher starts. Reading a new script with `/bin/sh` has no
/// such cost, so every fixture script links this one file, executed once per
/// test process before first use.
fn warm_dispatcher() -> &'static Path {
    const SCRIPT: &str = "#!/bin/sh\nexec /bin/sh \"$0.body\" \"$@\"\n";
    static DISPATCHER: OnceLock<PathBuf> = OnceLock::new();
    DISPATCHER.get_or_init(|| {
        let path = env::temp_dir().join("tempest-git-hook-dispatcher-v1");
        if !path.exists() {
            let staged = tempfile::Builder::new()
                .prefix("tempest-git-hook-")
                .tempfile()
                .unwrap()
                .into_temp_path();
            fs::write(&staged, SCRIPT).unwrap();
            // Read-only, so a write through any hook link fails instead of
            // changing every hook.
            fs::set_permissions(&staged, fs::Permissions::from_mode(0o555)).unwrap();
            Command::new(&staged).output().unwrap();
            match fs::hard_link(&staged, &path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), SCRIPT);
        // The dispatcher has no body of its own; running it only pays the
        // first-execution cost here rather than inside a test's deadline.
        Command::new(&path).output().unwrap();
        path
    })
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

pub struct SleepingHook {
    pid_file: PathBuf,
}

impl SleepingHook {
    pub fn watch_pid(pid_file: PathBuf) -> Self {
        Self { pid_file }
    }

    pub fn install(fixture: &Fixture, name: &str, before_sleep: &str) -> Self {
        Self::install_in(&fixture.root.join(".git/hooks"), name, before_sleep)
    }

    pub fn install_in(dir: &Path, name: &str, before_sleep: &str) -> Self {
        let pid_file = dir.join(format!("{name}.pid"));
        install_script(
            &dir.join(name),
            &format!(
                "{before_sleep}\nprintf '%s\\n' \"$$\" > {}\nexec /bin/sleep 60",
                quote(&pid_file)
            ),
        );
        Self { pid_file }
    }

    pub fn has_started(&self) -> bool {
        self.pid().is_some()
    }

    pub fn cancel_while_running<T: Send>(
        &self,
        cancel: &Cancel,
        work: impl FnOnce() -> T + Send,
    ) -> T {
        let result = thread::scope(|scope| {
            let work = scope.spawn(work);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.has_started() && !work.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            cancel.cancel();
            work.join().unwrap()
        });
        self.assert_gone();
        result
    }

    fn pid(&self) -> Option<libc::pid_t> {
        fs::read_to_string(&self.pid_file)
            .ok()?
            .trim()
            .parse::<libc::pid_t>()
            .ok()
            .filter(|&pid| pid > 1)
    }

    pub fn assert_gone(&self) {
        let pid = self.pid().expect("hook must record its PID");
        assert!(wait_for_exit(pid, || {}), "hook process {pid} survived");
        fs::remove_file(&self.pid_file).unwrap();
    }
}

impl Drop for SleepingHook {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            terminate_survivor(pid, "hook process", || {});
        }
    }
}

#[test]
fn sleeping_hook_drop_reports_a_survivor_and_waits_for_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let hook = SleepingHook {
        pid_file: tmp.path().join("hook.pid"),
    };
    let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let pid = child.id() as libc::pid_t;
    if let Err(error) = fs::write(&hook.pid_file, pid.to_string()) {
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("could not record hook PID: {error}");
    }
    let reap = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        child.wait().unwrap()
    });
    let result = std::panic::catch_unwind(|| drop(hook));
    // SAFETY: signal zero checks the PID of the child just created by this test.
    let exited = unsafe { libc::kill(pid, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    if !exited {
        // SAFETY: clean up the fixture process even if the guard regresses.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    let status = reap.join().unwrap();
    assert!(!status.success());
    assert!(result.is_err(), "drop did not report the survivor");
    assert!(exited, "drop returned before the child exited");
}
