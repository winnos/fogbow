use std::{
    any::Any,
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::Write as _,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    panic::catch_unwind,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};
use tempest_git::{Head, Repository, discover};
use tempest_process::find_executable;
use tempest_project::TrustStore;

pub(super) struct Fixture {
    _directory: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) support: PathBuf,
    home: PathBuf,
    config: PathBuf,
    git: PathBuf,
    path: OsString,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let directory = tempfile::Builder::new()
            .prefix("tempest-bookmarks-git-")
            .tempdir()
            .unwrap();
        let base = directory.path().canonicalize().unwrap();
        let bin = base.join("bin");
        let real_path = env::var_os("PATH").unwrap();
        let fixture = Self {
            _directory: directory,
            root: base.join("repo"),
            support: base.join("app-support"),
            home: base.join("home"),
            config: base.join("gitconfig"),
            git: find_executable(OsStr::new("git"), &real_path).unwrap(),
            path: env::join_paths(std::iter::once(bin.clone()).chain(env::split_paths(&real_path)))
                .unwrap(),
        };
        for directory in [&fixture.root, &fixture.home, &bin] {
            fs::create_dir(directory).unwrap();
        }
        fs::write(&fixture.config, []).unwrap();
        fs::write(
            bin.join("git.body"),
            format!(
                "export HOME={} GIT_CONFIG_GLOBAL={} GIT_CONFIG_NOSYSTEM=1\nexec {} \"$@\"\n",
                shell_quote(&fixture.home),
                shell_quote(&fixture.config),
                shell_quote(&fixture.git),
            ),
        )
        .unwrap();
        fs::hard_link(warmed_dispatcher(), bin.join("git")).unwrap();
        fixture.git(&["init", "--template=", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Tempest Test"),
            ("user.email", "tempest@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            fixture.git(&["config", key, value]);
        }
        fixture
    }

    pub(super) fn git(&self, args: &[&str]) {
        let output = fixture_output(
            Command::new(&self.git)
                .current_dir(&self.root)
                .env_clear()
                .env("PATH", &self.path)
                .env("HOME", &self.home)
                .env("GIT_CONFIG_GLOBAL", &self.config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("LC_ALL", "C")
                .args(args),
        );
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    pub(super) fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "--allow-empty", "-m", message]);
    }

    fn trust(&self) -> TrustStore {
        let mut trust = TrustStore::load(&self.support.join("trust"));
        trust.trust(&self.root).unwrap();
        trust
    }

    fn open(&self) -> Repository {
        Repository::open(
            discover(&self.root).unwrap(),
            &self.root,
            &self.trust(),
            &self.path,
        )
        .unwrap()
    }

    pub(super) fn head(&self) -> Head {
        self.open().status().unwrap().head
    }
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

fn warmed_dispatcher() -> &'static Path {
    const SCRIPT: &str = "#!/bin/sh\nif [ \"$1\" = --warm-fixture-dispatcher ]; then exit 0; fi\nexec /bin/sh \"$0.body\" \"$@\"\n";
    static DISPATCHER: OnceLock<PathBuf> = OnceLock::new();
    DISPATCHER.get_or_init(|| {
        let path = env::temp_dir().join("tempest-bookmarks-git-dispatcher-v1");
        if !path.exists() {
            let staged = tempfile::NamedTempFile::new().unwrap();
            fs::write(staged.path(), SCRIPT).unwrap();
            fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o555)).unwrap();
            match fs::hard_link(staged.path(), &path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("could not publish git fixture dispatcher: {error}"),
            }
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), SCRIPT);
        // Pay the first-exec cost before the timed repository calls.
        let output = fixture_output(Command::new(&path).arg("--warm-fixture-dispatcher"));
        assert!(
            output.status.success(),
            "git fixture dispatcher failed to warm"
        );
        path
    })
}

fn fixture_output(command: &mut Command) -> Output {
    // File output prevents inherited pipes from keeping the leader's wait open.
    let stdout = tempfile::NamedTempFile::new().unwrap();
    let stderr = tempfile::NamedTempFile::new().unwrap();
    let mut group = ProcessGroup::spawn(
        command
            .stdout(stdout.reopen().unwrap())
            .stderr(stderr.reopen().unwrap()),
    );
    let status = group.0.wait().unwrap();
    drop(group);
    Output {
        status,
        stdout: fs::read(stdout.path()).unwrap(),
        stderr: fs::read(stderr.path()).unwrap(),
    }
}

struct ProcessGroup(Child);

impl ProcessGroup {
    fn spawn(command: &mut Command) -> Self {
        Self(
            command
                .process_group(0)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> libc::pid_t {
        self.0.id() as libc::pid_t
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let target = -self.pid();
        if self.0.try_wait().is_ok_and(|status| status.is_some()) && process_gone(target) {
            return;
        }
        // SAFETY: This process group was created for the fixture child.
        if unsafe { libc::kill(target, libc::SIGKILL) } == -1 {
            // Reap the leader even if its group exited between probe and signal.
            let _ = self.0.kill();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let reaped = loop {
            if self.0.try_wait().is_ok_and(|status| status.is_some()) && process_gone(target) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let message = format!(
            "Git fixture process group {} survived teardown (reaped after SIGKILL: {reaped})",
            -target
        );
        if thread::panicking() {
            let _ = writeln!(io::stderr().lock(), "{message}");
        } else {
            panic!("{message}");
        }
    }
}

fn process_gone(target: libc::pid_t) -> bool {
    // SAFETY: Signal zero probes the fixture child or process group.
    (unsafe { libc::kill(target, 0) }) == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[test]
fn new_repository_reports_an_unborn_main_branch() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.head(),
        Head {
            branch: Some("main".into()),
            oid: None
        }
    );
    use std::os::unix::fs::MetadataExt;
    let launcher = fs::metadata(fixture._directory.path().join("bin/git")).unwrap();
    let dispatcher = fs::metadata(warmed_dispatcher()).unwrap();
    assert_eq!(
        (launcher.dev(), launcher.ino()),
        (dispatcher.dev(), dispatcher.ino())
    );
    assert_eq!(launcher.mode() & 0o222, 0);
    fixture.commit("first");
    assert!(fixture.head().oid.is_some());
}

fn panic_text(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap()
}

fn assert_reaped(pid: libc::pid_t) {
    let child_gone = process_gone(pid);
    let group_gone = process_gone(-pid);
    if !child_gone || !group_gone {
        // Clean up even if the guard under test regresses.
        // SAFETY: This test owns the process group and its leader.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
    }
    assert!(child_gone, "child PID must return ESRCH after teardown");
    assert!(group_gone, "process group must return ESRCH after teardown");
}

#[test]
fn dropping_a_live_child_reports_and_reaps_it_even_during_unwind() {
    let group = ProcessGroup::spawn(Command::new("/bin/sleep").arg("60"));
    let pid = group.pid();
    let result = catch_unwind(|| drop(group));
    assert_reaped(pid);
    let failure = result.expect_err("drop must report the survivor");
    assert!(panic_text(failure.as_ref()).contains("survived teardown"));

    let group = ProcessGroup::spawn(Command::new("/bin/sleep").arg("60"));
    let pid = group.pid();
    let result = catch_unwind(|| {
        let _group = group;
        panic!("intentional unwind");
    });
    assert_reaped(pid);
    assert_eq!(
        panic_text(result.unwrap_err().as_ref()),
        "intentional unwind"
    );
}
