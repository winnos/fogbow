use std::{
    env,
    ffi::OsString,
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

use tempest_git::{Repository, discover, fixture};
use tempest_project::TrustStore;

pub(crate) const WAIT: Duration = Duration::from_secs(5);
pub(crate) const WATCH_SETUP_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct Fixture {
    _temporary: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) support: PathBuf,
    pub(crate) path_env: OsString,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let root = base.join("repo");
        let bin = base.join("bin");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&bin).unwrap();
        let path = env::var_os("PATH").unwrap_or_default();
        // The session invokes the real Git CLI using an isolated environment.
        install_script(
            &bin.join("git"),
            &format!(
                "export PATH={}\nexport GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ALLOW_PROTOCOL=file\nexport GIT_AUTHOR_DATE=2025-01-01T00:00:00Z GIT_COMMITTER_DATE=2025-01-01T00:00:00Z\nexec git \"$@\"",
                quote(Path::new(&path)),
            ),
        );
        let path_env =
            env::join_paths(std::iter::once(bin).chain(env::split_paths(&path))).unwrap();
        let fixture = Self {
            _temporary: temporary,
            root,
            support: base.join("support"),
            path_env,
        };
        fixture.git(&["init", "-b", "main"]);
        fixture.git(&["config", "user.name", "Tempest Test"]);
        fixture.git(&["config", "user.email", "tempest@example.invalid"]);
        fixture.git(&["config", "core.hooksPath", ".git/hooks"]);
        fixture
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        fixture::git(&self.root, args).unwrap()
    }

    pub(crate) fn commit_file(&self, name: &str, text: &str) -> String {
        fs::write(self.root.join(name), text).unwrap();
        self.git(&["add", "--", name]);
        self.git(&["commit", "-m", name]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub(crate) fn bare_remote(&self) -> String {
        let path = self.root.with_file_name("remote.git");
        self.git(&["init", "--bare", "-b", "main", path.to_str().unwrap()]);
        let url = format!("file://{}", path.display());
        self.git(&["remote", "add", "origin", &url]);
        url
    }

    pub(crate) fn trust(&self, path: &Path) -> TrustStore {
        let mut store = TrustStore::load(&self.support);
        store.trust(path).unwrap();
        store
    }

    pub(crate) fn open(&self) -> Repository {
        Repository::open(
            discover(&self.root).unwrap(),
            &self.root,
            &self.trust(&self.root),
            &self.path_env,
        )
        .unwrap()
    }

    pub(crate) fn sleeping_hook(&self, name: &str) -> HeldHook {
        self.held_hook(name, "")
    }

    pub(crate) fn sleeping_hook_ignoring_term(&self, name: &str) -> HeldHook {
        self.held_hook(name, "trap '' TERM\n")
    }

    pub(crate) fn held_hook(&self, name: &str, setup: &str) -> HeldHook {
        let socket = self.root.with_file_name("hook.sock");
        let receiver = UnixListener::bind(&socket).unwrap();
        install_script(
            &self.root.join(".git/hooks").join(name),
            &format!("{setup}exec /usr/bin/nc -d -U {}", quote(&socket)),
        );
        HeldHook(receiver)
    }
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

fn install_script(path: &Path, script: &str) {
    fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

pub(crate) struct HeldHook(UnixListener);

impl HeldHook {
    pub(crate) fn wait_until_running(&self) -> UnixStream {
        let mut fd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: the listener owns this fd and poll receives one live pollfd.
        let result = unsafe { libc::poll(&mut fd, 1, WAIT.as_millis() as i32) };
        assert_eq!(
            result,
            1,
            "hook did not connect: {}",
            io::Error::last_os_error()
        );
        let (socket, _) = self.0.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        socket
    }
}

pub(crate) fn wait_for_welcome(visual: &mut gpui::VisualTestContext) {
    let started = std::time::Instant::now();
    loop {
        visual.run_until_parked();
        if visual.debug_bounds("welcome-open-folder").is_some() {
            return;
        }
        assert!(
            started.elapsed() < WAIT,
            "Close Project did not reach welcome"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn assert_hook_stopped(mut socket: UnixStream, action: &str) {
    use std::io::Read;

    socket.set_nonblocking(true).unwrap();
    assert!(
        matches!(socket.read(&mut [0]), Ok(0)),
        "the Git hook survived {action}"
    );
}
