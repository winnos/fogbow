#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use tempest_project::TrustStore;
use tempest_scaffold::{
    Language, Scaffold, ScaffoldError, ScaffoldEvent, ScaffoldRequest, Summary, Template, start,
};

#[path = "scaffold/catalogue.rs"]
mod catalogue;
#[path = "scaffold/generate.rs"]
mod generate;
#[path = "scaffold/install.rs"]
mod install;
#[path = "scaffold/real.rs"]
mod real;

const TIMEOUT: Duration = Duration::from_secs(8);

const FAKE_NPM: &str = r#"
set -eu
if [ "$1" = install ]; then
    printf '%s\n' "$$" > ../install.pid
    printf 'cwd=%s\nPATH=%s\noffline=%s\nanalytics=%s\n' "$PWD" "$PATH" "${npm_config_offline-unset}" "${NG_CLI_ANALYTICS-unset}" >> ../npm.log
    printf 'arg=%s\n' "$@" >> ../npm.log
    printf '{}' > package-lock.json
    printf 'install stdout\n'
    ${install_behavior}
    exit 0
fi
printf '%s\n' "$$" > npm.pid
printf 'cwd=%s\nPATH=%s\noffline=%s\nanalytics=%s\n' "$PWD" "$PATH" "${npm_config_offline-unset}" "${NG_CLI_ANALYTICS-unset}" > npm.log
printf 'arg=%s\n' "$@" >> npm.log
shift 4
case "$1" in ng|sv) shift ;; esac
target="$2"
/bin/mkdir -p "$target/src" "$target/node_modules" "$target/.git"
printf '{"scripts":{"dev":"vite","start":"ng serve"}}' > "$target/package.json"
printf 'entry' > "$target/src/entry.js"
printf 'readme' > "$target/README.md"
printf 'dependency' > "$target/node_modules/dependency.js"
printf 'git' > "$target/.git/config"
/bin/ln -s / "$target/link"
printf 'generator stdout\n'
printf 'generator stderr\n' >&2
${behavior}
"#;

struct Fixture {
    _temp: tempfile::TempDir,
    parent: PathBuf,
    bin: PathBuf,
    target: PathBuf,
    trust: TrustStore,
}

impl Fixture {
    fn new(behavior: &str) -> Self {
        Self::with_behaviors(behavior, "")
    }

    fn with_behaviors(generate: &str, install: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let parent = root.join("projects");
        let target = parent.join("new-app");
        let bin = root.join("bin");
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&bin).unwrap();
        shim_npm(
            &bin,
            &FAKE_NPM
                .replace("${behavior}", generate)
                .replace("${install_behavior}", install),
        );
        let trust = TrustStore::load(root.join("trust"));
        Self {
            _temp: temp,
            parent,
            bin,
            target,
            trust,
        }
    }

    fn request(&self, template: Template, language: Language) -> ScaffoldRequest<'_> {
        ScaffoldRequest {
            template,
            language,
            target: &self.target,
            path_env: self.bin.as_os_str(),
            network: false,
            confirmed_trust: true,
        }
    }

    fn start(&self) -> Scaffold {
        start(
            &self.request(Template::React, Language::TypeScript),
            &self.trust,
        )
        .unwrap()
    }

    fn finish(&self, scaffold: &Scaffold) -> (Vec<ScaffoldEvent>, Result<Summary, ScaffoldError>) {
        let result = drain(scaffold, Instant::now() + TIMEOUT);
        assert_exited(&self.parent.join("npm.pid"));
        let install_pid = self.parent.join("install.pid");
        if install_pid.exists() {
            assert_exited(&install_pid);
        }
        result
    }

    fn log(&self) -> String {
        fs::read_to_string(self.parent.join("npm.log")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for file in [
            self.parent.join("sleep.pid"),
            self.parent.join("npm.pid"),
            self.target.join("sleep.pid"),
            self.parent.join("install.pid"),
        ] {
            if let Some(pid) = read_pid(&file) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

fn tool_wrapper() -> PathBuf {
    static WRAPPER_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = WRAPPER_DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("tool");
        fs::write(
            &wrapper,
            "#!/bin/sh\nexec /bin/sh \"$(/usr/bin/dirname \"$0\")/tool.sh\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.path().join("tool.sh"), "exit 0\n").unwrap();
        assert!(Command::new(wrapper).status().unwrap().success());
        dir
    });
    dir.path().join("tool")
}

fn shim_npm(bin: &Path, script: &str) {
    fs::write(bin.join("tool.sh"), script).unwrap();
    symlink(tool_wrapper(), bin.join("npm")).unwrap();
}

fn drain(
    scaffold: &Scaffold,
    deadline: Instant,
) -> (Vec<ScaffoldEvent>, Result<Summary, ScaffoldError>) {
    let mut events = Vec::new();
    loop {
        match scaffold
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(ScaffoldEvent::Finished(result)) => return (events, result),
            Ok(event) => events.push(event),
            Err(error) => panic!("scaffold did not finish ({error}): {events:?}"),
        }
    }
}

fn read_pid(file: &Path) -> Option<libc::pid_t> {
    fs::read_to_string(file)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|&pid| pid > 0)
}

fn wait_for_pid(file: &Path) {
    let deadline = Instant::now() + TIMEOUT;
    while read_pid(file).is_none() {
        assert!(Instant::now() < deadline, "child did not write {file:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_exited(file: &Path) {
    let pid = read_pid(file).unwrap_or_else(|| panic!("child did not write {file:?}"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            fs::remove_file(file).unwrap();
            return;
        }
        assert!(
            Instant::now() < deadline,
            "child {pid} from {file:?} survived"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
