use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
};

use tempest_git::{Repository, discover};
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
        let launcher = bin.join("git");
        fs::write(
            &launcher,
            format!(
                "#!/bin/sh\n: > {}\nexport HOME={} GIT_CONFIG_GLOBAL={} GIT_CONFIG_NOSYSTEM=1\nexec {} \"$@\"\n",
                quote(&fixture.marker),
                quote(&fixture.home),
                quote(&fixture.config),
                quote(&fixture.git),
            ),
        )
        .unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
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

    pub fn commit_at(&self, message: &str, unix_time: i64) {
        self.git(&["add", "-A"]);
        let timestamp = format!("@{unix_time} +0000");
        let output = self
            .git_command()
            .env("GIT_AUTHOR_DATE", &timestamp)
            .env("GIT_COMMITTER_DATE", &timestamp)
            .args(["commit", "-m", message])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Install `body` as a hook. The hook file is a hard link to one shared,
    /// already executed dispatcher that runs `body` with `/bin/sh`.
    pub fn hook(&self, name: &str, body: &str) {
        let hooks = self.root.join(".git/hooks");
        fs::write(hooks.join(format!("{name}.body")), format!("{body}\n")).unwrap();
        let path = hooks.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("{error}"),
        }
        fs::hard_link(warm_hook_dispatcher(), path).unwrap();
    }

    pub fn git_output(&self, args: &[impl AsRef<OsStr>]) -> Output {
        self.git_command().args(args).output().unwrap()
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

/// macOS assesses an executable file the first time it is executed, which can
/// take seconds under load and would consume a hook test's deadline before the
/// hook starts. Reading a new script with `/bin/sh` has no such cost, so every
/// hook links this one file, executed once per test process before first use.
fn warm_hook_dispatcher() -> &'static Path {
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
    pub fn install(fixture: &Fixture, name: &str, before_sleep: &str) -> Self {
        let pid_file = fixture.root.join(".git").join(format!("{name}.pid"));
        fixture.hook(
            name,
            &format!(
                "{before_sleep}\nprintf '%s\\n' \"$$\" > {}\nexec /bin/sleep 60",
                quote(&pid_file)
            ),
        );
        Self { pid_file }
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
        use std::{
            io, thread,
            time::{Duration, Instant},
        };

        let pid = self.pid().expect("hook must record its PID");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            // SAFETY: signal zero checks the fixture's positive PID without sending a signal.
            if unsafe { libc::kill(pid, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                fs::remove_file(&self.pid_file).unwrap();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("hook process {pid} survived");
    }
}

impl Drop for SleepingHook {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            // SAFETY: the PID belongs to the fixture's hook, which execs the sleep process.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}
