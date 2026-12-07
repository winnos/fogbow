#![cfg(target_os = "macos")]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    sync::{Mutex, MutexGuard},
    thread,
    time::{Duration, Instant, SystemTime},
};

static SCENE_WINDOW: Mutex<()> = Mutex::new(());

struct Scene {
    child: Child,
    groups: BTreeSet<i32>,
    log: PathBuf,
    runtime: PathBuf,
    _temp: tempfile::TempDir,
    _window: MutexGuard<'static, ()>,
}

impl Scene {
    fn start(name: &str) -> Option<Self> {
        if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
            eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
            return None;
        }
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let bin = sample.join("node_modules/.bin");
        let projectless = matches!(name, "welcome" | "welcome-search" | "welcome-empty");
        if !projectless && !bin.join("typescript-language-server").is_file() {
            eprintln!("skipped: the prepared TypeScript fixture is missing");
            return None;
        }
        Some(Self::start_fixture(name, &sample))
    }

    fn start_fixture(name: &str, sample: &Path) -> Self {
        // The scene driver waits for the native window to be active.
        let window = SCENE_WINDOW
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join(sample.file_name().unwrap());
        let projectless = matches!(name, "welcome" | "welcome-search" | "welcome-empty");
        let mut command = Command::new(env!("CARGO_BIN_EXE_tempest"));
        if name == "perf-power-save" {
            command.env("TEMPEST_MEASURE", "1");
        }
        if !projectless {
            assert!(
                Command::new("/bin/cp")
                    .arg("-R")
                    .arg(sample)
                    .arg(&fixture)
                    .status()
                    .unwrap()
                    .success()
            );
            command.arg(fixture);
        }
        let runtime = temp.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        let log = temp.path().join("scene.log");
        let output = File::create(&log).unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            [sample.join("node_modules/.bin")]
                .into_iter()
                .chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let child = command
            .env("TEMPEST_SCENE", name)
            .env("TEMPEST_APPEARANCE", "dark")
            .env("TMPDIR", &runtime)
            .env("PATH", path)
            .env("npm_config_offline", "true")
            .process_group(0)
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        Self {
            child,
            groups: BTreeSet::new(),
            log,
            runtime,
            _temp: temp,
            _window: window,
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    fn wait_ready(&mut self) {
        let marker = format!("tempest-scene-ready pid={} ", self.child.id());
        let deadline = Instant::now() + Duration::from_secs(35);
        while !self.log().lines().any(|line| line.starts_with(&marker)) {
            assert!(
                self.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "scene did not reach readiness\n{}",
                self.log()
            );
            thread::sleep(Duration::from_millis(40));
        }
    }

    fn record_groups(&mut self) -> Option<i32> {
        let output = Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=,ppid=,pgid=,command="])
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8_lossy(&output.stdout);
        let rows: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?.parse::<i32>().ok()?;
                let parent = fields.next()?.parse::<i32>().ok()?;
                let group = fields.next()?.parse::<i32>().ok()?;
                Some((pid, parent, group, line))
            })
            .collect();
        let app = self.child.id() as i32;
        let mut descendants = BTreeSet::from([app]);
        loop {
            let count = descendants.len();
            for &(pid, parent, _, _) in &rows {
                if descendants.contains(&parent) {
                    descendants.insert(pid);
                }
            }
            if descendants.len() == count {
                break;
            }
        }
        let mut server_group = None;
        for &(pid, _, group, command) in &rows {
            if pid != app && group > 1 && descendants.contains(&pid) {
                self.groups.insert(group);
                if command.contains("/typescript/lib/tsserver.js") {
                    server_group = Some(group);
                }
            }
        }
        server_group
    }

    fn wait_for_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "app did not quit\n{}",
                self.log()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.record_groups();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        for &group in &self.groups {
            if group_exists(group) {
                unsafe { libc::killpg(group, libc::SIGKILL) };
            }
        }
    }
}

fn group_exists(group: i32) -> bool {
    (unsafe { libc::killpg(group, 0) == 0 })
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[test]
fn agent_chat_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent-chat-sample");
    for name in [
        "agent-chat-empty",
        "agent-chat-not-installed",
        "agent-chat-untrusted",
    ] {
        let mut scene = Scene::start_fixture(name, &sample);
        scene.wait_ready();
        let support = fs::read_dir(&scene.runtime)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.join("bin").is_dir())
            .unwrap_or_else(|| panic!("{name}: staged PATH disappeared at ready"));
        let root = scene._temp.path().join("agent-chat-sample");
        for _ in 0..2 {
            assert!(root.join("src/lib.rs").is_file(), "{name}");
            assert!(support.join("bin").is_dir(), "{name}");
            assert_eq!(
                support.join("bin/claude").is_file(),
                name != "agent-chat-not-installed"
            );
            assert!(!support.join("bin/claude.pid").exists(), "{name}");
            thread::sleep(Duration::from_millis(120));
        }
    }
}

fn files(root: &Path) -> BTreeMap<PathBuf, (SystemTime, u64)> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).unwrap();
        if metadata.is_dir() {
            result.extend(files(&path));
        } else {
            result.insert(path, (metadata.modified().unwrap(), metadata.len()));
        }
    }
    result
}

#[test]
fn scene_project_root_outlives_the_ready_line() {
    for name in ["tests-gutter-icons", "debug-console"] {
        let Some(mut scene) = Scene::start(name) else {
            return;
        };
        scene.wait_ready();
        let root = fs::read_dir(&scene.runtime)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| {
                if name == "debug-console" {
                    path.join("debugger-sample")
                } else {
                    path
                }
            })
            .find(|path| {
                path.is_dir()
                    && (name == "debug-console"
                        || path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with("tempest-test-scene-"))
            })
            .unwrap_or_else(|| panic!("{name}: project root missing at ready\n{}", scene.log()));
        assert!(
            fs::read_dir(&root).unwrap().next().is_some(),
            "{name}: empty project root"
        );

        thread::sleep(Duration::from_secs(1));
        assert!(
            root.is_dir(),
            "{name}: project root disappeared after ready"
        );
        let log = scene.log();
        assert!(!log.contains("tempest-project-tree:"), "{name}\n{log}");

        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
        assert!(!root.exists(), "{name}: project root survived quit");
        fs::remove_dir_all(&scene.runtime).unwrap();
    }
}

#[test]
fn web_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    let staging = tempfile::tempdir().unwrap();
    let fixture = staging.path().join("web-sample");
    fs::create_dir_all(fixture.join("styles")).unwrap();
    let cases = [
        ("web-css-highlight", "styles/app.css"),
        ("web-scss-highlight", "styles/theme.scss"),
        ("web-less-highlight", "styles/legacy.less"),
        ("web-html-highlight", "index.html"),
        ("web-css-diagnostics", "styles/app.css"),
        ("web-status-css-ready", "styles/app.css"),
        ("web-status-not-installed", "styles/app.css"),
        ("web-settings-languages", "styles/app.css"),
        ("web-stylelint-problems", "styles/app.css"),
        ("web-stylelint-actions", "styles/app.css"),
    ];
    for (_, file) in cases {
        fs::copy(source.join(file), fixture.join(file)).unwrap();
    }
    for (name, file) in cases {
        let mut scene = Scene::start_fixture(name, &fixture);
        scene.wait_ready();
        let path = scene._temp.path().join("web-sample").join(file);
        let contents = fs::read(fixture.join(file)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), contents, "{name} at ready");
        thread::sleep(Duration::from_secs(1));
        assert_eq!(fs::read(&path).unwrap(), contents, "{name} after ready");
        assert!(scene.child.try_wait().unwrap().is_none(), "{name} exited");
        assert!(
            !scene.log().contains("tempest-project-tree:"),
            "{name}\n{}",
            scene.log()
        );
        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
    }
}

#[test]
fn signal_quit_reaps_native_scene_process_groups() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let Some(mut scene) = Scene::start("gutter-breakpoints") else {
            return;
        };
        scene.wait_ready();
        let deadline = Instant::now() + Duration::from_secs(5);
        let server_group = loop {
            if let Some(group) = scene.record_groups() {
                break group;
            }
            assert!(
                Instant::now() < deadline,
                "tsserver did not start\n{}",
                scene.log()
            );
            thread::sleep(Duration::from_millis(10));
        };
        if signal == libc::SIGHUP {
            assert_ne!(server_group, scene.child.id() as i32);
            // A stopped server cannot reply to shutdown or exit on stdin EOF.
            assert_eq!(unsafe { libc::killpg(server_group, libc::SIGSTOP) }, 0);
        }
        let quit_started = Instant::now();
        assert_eq!(unsafe { libc::kill(scene.child.id() as i32, signal) }, 0);
        let status = scene.wait_for_exit();
        let quit_elapsed = quit_started.elapsed();
        let survivors: Vec<_> = scene
            .groups
            .iter()
            .copied()
            .filter(|&pgid| group_exists(pgid))
            .collect();
        assert!(
            survivors.is_empty(),
            "signal {signal}: groups {survivors:?} outlived Tempest ({status})"
        );
        assert!(status.success(), "signal {signal}: {status}");
        assert!(
            quit_elapsed < Duration::from_secs(3),
            "signal {signal}: Tempest took {quit_elapsed:?} to quit"
        );
        let at_exit = files(&scene.runtime);
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            files(&scene.runtime),
            at_exit,
            "runtime files changed after quit"
        );
        fs::remove_dir_all(&scene.runtime).unwrap();
    }
}

#[test]
fn header_running_scene_reaps_its_child_on_sigterm() {
    let Some(mut scene) = Scene::start("header-running") else {
        return;
    };
    scene.wait_ready();
    scene.record_groups();
    assert!(
        !scene.groups.is_empty(),
        "header run child missing at ready"
    );
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success());
    for &group in &scene.groups {
        assert!(!group_exists(group), "run group {group} survived quit");
    }
}

#[test]
fn a_launch_with_no_folder_reaches_the_welcome_scene() {
    let Some(mut scene) = Scene::start("welcome-search") else {
        return;
    };
    scene.wait_ready();
    assert!(!scene._temp.path().join("ts-sample").exists());
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success());
}

#[test]
fn signal_quit_reaps_the_eslint_worker_process_group() {
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/eslint-flat");
    assert!(
        fixture.join("node_modules/.bin/eslint").is_file()
            && fixture.join("eslint.config.mjs").is_file()
            && fixture.join("flat.js").is_file(),
        "ESLint fixture is missing: run fixtures/ts-sample/prepare.sh"
    );
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let mut scene = Scene::start_fixture("quality-worker-live", &fixture);
        scene.wait_ready();
        let pid = scene
            .log()
            .lines()
            .find_map(|line| {
                line.strip_prefix("tempest-scene-eslint-worker pid=")?
                    .parse::<i32>()
                    .ok()
            })
            .expect("live scene must report the ESLint worker PID");
        let group = unsafe { libc::getpgid(pid) };
        assert_eq!(group, pid, "ESLint must lead its own process group");
        scene.record_groups();
        assert!(
            scene.groups.contains(&group),
            "ESLint must belong to this app instance"
        );
        // A stopped worker cannot exit on app EOF alone.
        assert_eq!(unsafe { libc::killpg(group, libc::SIGSTOP) }, 0);
        assert_eq!(unsafe { libc::kill(scene.child.id() as i32, signal) }, 0);
        let status = scene.wait_for_exit();
        assert!(
            status.success(),
            "signal {signal}: {status}\n{}",
            scene.log()
        );
        assert!(
            !group_exists(group),
            "signal {signal}: ESLint process group {group} survived"
        );
    }
}

#[test]
fn problems_scene_fixtures_outlive_the_ready_line() {
    for name in [
        "problems-window-file",
        "problems-window-project",
        "problems-window-filtered",
        "problems-window-empty",
        "problems-window-project-errors",
        "problems-window-untrusted",
        "eslint-diagnostic-hover",
        "problems-window-eslint",
        "quality-notice",
    ] {
        let Some(mut scene) = Scene::start(name) else {
            return;
        };
        scene.wait_ready();
        let root = fs::read_dir(&scene.runtime)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("tempest-problems-")
            })
            .unwrap_or_else(|| panic!("{name}: fixture root missing at ready\n{}", scene.log()));
        assert!(root.join("src").is_dir(), "{name}: fixture has no sources");

        thread::sleep(Duration::from_secs(1));
        assert!(
            root.join("src").is_dir(),
            "{name}: fixture disappeared after ready"
        );
        let log = scene.log();
        assert!(!log.contains("tempest-scene-failed"), "{name}\n{log}");

        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
        assert!(!root.exists(), "{name}: fixture survived quit");
        fs::remove_dir_all(&scene.runtime).unwrap();
    }
}

#[test]
fn sigterm_reaps_a_running_prettier_process_group() {
    use std::os::unix::fs::PermissionsExt;

    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("prettier-project");
    let bin = root.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"prettier":"3.9.10"}}"#,
    )
    .unwrap();
    fs::write(root.join("prettier.ts"), "let a=1;\n").unwrap();
    for (name, script) in [
        ("node", "#!/bin/sh\nexit 0\n"),
        (
            "prettier",
            "#!/bin/sh\n/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > pids\nwait\n",
        ),
    ] {
        let path = bin.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut scene = Scene::start_fixture("quality-prettier-live", &root);
    scene.wait_ready();
    let pids = scene._temp.path().join("prettier-project/pids");
    let deadline = Instant::now() + Duration::from_secs(8);
    let (leader, descendant): (i32, i32) = loop {
        if let Ok(pids) = fs::read_to_string(&pids)
            && let Some((leader, descendant)) = pids
                .strip_suffix("\n")
                .and_then(|line| line.split_once(' '))
        {
            break (leader.parse().unwrap(), descendant.parse().unwrap());
        }
        assert!(
            Instant::now() < deadline,
            "Prettier did not start\n{}",
            scene.log()
        );
        thread::sleep(Duration::from_millis(10));
    };
    scene.record_groups();
    assert!(scene.groups.contains(&leader));
    assert_eq!(unsafe { libc::getpgid(descendant) }, leader);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    let status = scene.wait_for_exit();
    assert!(status.success(), "{status}\n{}", scene.log());
    assert!(
        !group_exists(leader),
        "Prettier process group {leader} survived SIGTERM"
    );
}

#[test]
fn sigterm_reaps_a_running_agent() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent-chat-sample");
    let mut scene = Scene::start_fixture("agent-chat-busy", &sample);
    scene.wait_ready();
    let agent: libc::pid_t = fs::read_dir(&scene.runtime)
        .unwrap()
        .find_map(|entry| fs::read_to_string(entry.unwrap().path().join("bin/claude.pid")).ok())
        .expect("running agent PID at ready")
        .parse()
        .unwrap();
    scene.record_groups();
    assert!(scene.groups.contains(&agent));
    assert_eq!(unsafe { libc::kill(agent, 0) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    let status = scene.wait_for_exit();
    assert!(status.success(), "{status}\n{}", scene.log());
    let deadline = Instant::now() + Duration::from_secs(10);
    while group_exists(agent) {
        assert!(
            Instant::now() < deadline,
            "fake agent {agent} survived SIGTERM"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn agent_chat_diff_scene_submits_a_ready_frame() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent-chat-sample");
    let mut scene = Scene::start_fixture("agent-chat-diff-tab", &sample);
    scene.wait_ready();
}

#[test]
fn breakpoint_scene_roots_outlive_the_ready_line() {
    let Some(mut scene) = Scene::start("gutter-breakpoint-kinds") else {
        return;
    };
    scene.wait_ready();
    let root = fs::read_dir(&scene.runtime)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("tempest-breakpoint-scene-")
        })
        .unwrap_or_else(|| panic!("breakpoint fixture missing at ready\n{}", scene.log()));
    let source = fs::read_to_string(root.join("breakpoints.js")).unwrap();
    assert!(source.lines().count() >= 9);
    thread::sleep(Duration::from_secs(1));
    assert!(
        root.join("breakpoints.js").is_file(),
        "breakpoint fixture disappeared after ready"
    );
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(
        scene.wait_for_exit().success(),
        "breakpoint scene failed to quit"
    );
    assert!(!root.exists(), "breakpoint fixture survived quit");
}

#[test]
fn json_scene_roots_outlive_the_ready_line() {
    let Some(mut scene) = Scene::start("jsonc-comments") else {
        return;
    };
    scene.wait_ready();
    let root = fs::read_dir(&scene.runtime)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("tempest-json-scene-")
        })
        .unwrap_or_else(|| panic!("JSON fixture missing at ready\n{}", scene.log()));
    let file = root.join(".vscode/settings.json");
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("editor.tabSize")
    );
    thread::sleep(Duration::from_secs(1));
    assert!(file.is_file(), "JSON fixture disappeared after ready");
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success());
    assert!(!root.exists(), "JSON fixture survived quit");
}

#[test]
fn debug_console_and_attach_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    // These scenes generate their own project roots and need no TypeScript fixture.
    let sample = tempfile::tempdir().unwrap();
    for name in [
        "debug-console-repl",
        "debug-console-multiline",
        "debug-console-telex",
        "debug-console-completion",
        "debug-console-running",
        "debug-attach-picker",
        "debug-attach-picker-telex",
        "debug-attach-picker-empty",
        "debug-attached",
    ] {
        tempest_ui::state::scenes::find(name).expect(name);
        let mut scene = Scene::start_fixture(name, sample.path());
        scene.wait_ready();
        let root = fs::read_dir(&scene.runtime)
            .unwrap()
            .map(|entry| entry.unwrap().path().join("debugger-sample"))
            .find(|path| path.is_dir())
            .unwrap_or_else(|| panic!("{name}: debug fixture missing at ready\n{}", scene.log()));
        assert!(
            fs::read_to_string(root.join("server.js"))
                .unwrap()
                .contains("function start()"),
            "{name}"
        );
        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
        assert!(!root.exists(), "{name}: debug fixture survived quit");
    }
}
// The existing CSS workload opens a real editor document while leaving the
// folder untrusted. Put the fixture server on PATH, outside the staged root.
#[test]
fn signal_quit_reaps_the_css_language_server_process_group() {
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("web-project");
    let bin = fixture.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(root.join("perf")).unwrap();
    fs::write(
        root.join("perf/large.css"),
        ".card { color: red; }\n".repeat(1500),
    )
    .unwrap();
    std::os::unix::fs::symlink("/usr/bin/python3", bin.join("node")).unwrap();
    let server = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tempest-ui/src/web_lsp/fake-web-server.py")
        .canonicalize()
        .unwrap();
    // Copy the fixture so its external-launch working directory is test-owned.
    fs::copy(server, bin.join("vscode-css-language-server")).unwrap();
    let runtime = fixture.path().join("runtime");
    fs::create_dir(&runtime).unwrap();
    let log = fixture.path().join("scene.log");
    let output = File::create(&log).unwrap();
    let window = SCENE_WINDOW
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let child = Command::new(env!("CARGO_BIN_EXE_tempest"))
        .arg(root)
        .env("TEMPEST_SCENE", "perf-web")
        .env("TEMPEST_MEASURE", "1")
        .env("TMPDIR", &runtime)
        .env(
            "PATH",
            std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                .unwrap(),
        )
        .process_group(0)
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let mut scene = Scene {
        child,
        groups: BTreeSet::new(),
        log,
        runtime,
        _temp: fixture,
        _window: window,
    };
    let deadline = Instant::now() + Duration::from_secs(35);
    let group = loop {
        let opened = fs::read_dir(&bin).unwrap().find_map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let pid = name
                .to_str()?
                .strip_prefix("web-lsp-")?
                .strip_suffix(".jsonl")?;
            let messages = fs::read_to_string(entry.path()).unwrap();
            (messages.contains("\"textDocument/didOpen\"") && messages.contains("perf/large.css"))
                .then(|| pid.parse::<i32>().unwrap())
        });
        if let Some(group) = opened {
            break group;
        }
        assert!(
            scene.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "CSS server did not open the native editor document\n{}",
            scene.log()
        );
        thread::sleep(Duration::from_millis(10));
    };
    scene.record_groups();
    assert!(scene.groups.contains(&group));
    assert_eq!(unsafe { libc::getpgid(group) }, group);
    assert_eq!(unsafe { libc::killpg(group, libc::SIGSTOP) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    let status = scene.wait_for_exit();
    assert!(status.success(), "{status}\n{}", scene.log());
    assert!(
        !group_exists(group),
        "CSS server group {group} survived SIGTERM"
    );
}

#[test]
fn pinned_css_language_server_completion_scene_settles_and_sigterm_reaps_it() {
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    assert!(
        sample
            .join("node_modules/.bin/vscode-css-language-server")
            .is_file(),
        "Run fixtures/web-sample/prepare.sh first"
    );
    let mut scene = Scene::start_fixture("web-css-completion-live", &sample);
    scene.wait_ready();
    scene.record_groups();
    let css_group = scene
        .groups
        .iter()
        .copied()
        .find(|group| {
            let process = Command::new("/bin/ps")
                .args(["-p", &group.to_string(), "-o", "command="])
                .output()
                .unwrap();
            String::from_utf8_lossy(&process.stdout).contains("vscode-css-language-server")
        })
        .expect("the ready scene has a live CSS server process group");
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    assert!(
        !group_exists(css_group),
        "CSS group {css_group} survived SIGTERM"
    );
}

#[test]
fn signal_quit_reaps_rust_analyzer_and_its_cargo_group() {
    use std::os::unix::fs::PermissionsExt;

    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    for forced in [false, true] {
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path().join("rust-project");
        let bin = root.join("node_modules/.bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn example() {}\n").unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"example\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let server = bin.join("rust-analyzer");
        fs::write(
            &server,
            include_bytes!("../../tempest-ui/src/rust_lsp/fake-rust-analyzer.py"),
        )
        .unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
        let metadata = bin.join("cargo");
        fs::write(
            &metadata,
            r#"#!/bin/sh
case "$1" in
    metadata)
        printf '%s' "$$" > cargo-metadata.pid
        exec /bin/sleep 60
        ;;
    test)
        if [ -f stall-rust-shutdown ]; then
            trap '' TERM
        fi
        /bin/sleep 60 &
        child=$!
        if [ ! -f stall-rust-shutdown ]; then
            trap 'wait "$child" || :; exit 0' TERM
        fi
        printf '%s %s\n' "$$" "$child" > cargo-test.pid
        wait "$child"
        ;;
    *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&metadata, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("hold-cargo-test-for-shutdown"), "").unwrap();
        if forced {
            fs::write(root.join("stall-rust-shutdown"), "").unwrap();
        }
        let mut scene = Scene::start_fixture("rust-server-live", &root);
        scene.wait_ready();
        let project = scene._temp.path().join("rust-project");
        let deadline = Instant::now() + Duration::from_secs(5);
        let metadata = loop {
            if let Some(pid) = fs::read_to_string(project.join("cargo-metadata.pid"))
                .ok()
                .and_then(|text| text.parse::<i32>().ok())
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "Cargo metadata did not start");
            thread::sleep(Duration::from_millis(10));
        };
        let (test, test_binary) = loop {
            if let Some(pids) = fs::read_to_string(project.join("cargo-test.pid"))
                .ok()
                .and_then(|text| {
                    let (test, binary) = text.trim().split_once(' ')?;
                    Some((test.parse::<i32>().ok()?, binary.parse::<i32>().ok()?))
                })
            {
                break pids;
            }
            assert!(
                Instant::now() < deadline,
                "Cargo test did not start\n{}",
                scene.log()
            );
            thread::sleep(Duration::from_millis(10));
        };
        scene.record_groups();
        assert!(scene.groups.contains(&metadata));
        assert!(scene.groups.contains(&test));
        assert_eq!(unsafe { libc::getpgid(test_binary) }, test);
        let analyzer = fs::read_to_string(project.join("rust-analyzer-started"))
            .unwrap()
            .parse::<i32>()
            .unwrap();
        let pids = fs::read_to_string(project.join("rust-cargo-pids")).unwrap();
        let (cargo, descendant) = pids.trim().split_once(' ').unwrap();
        let cargo = cargo.parse::<i32>().unwrap();
        let descendant = descendant.parse::<i32>().unwrap();
        assert!(scene.groups.contains(&analyzer) && scene.groups.contains(&cargo));
        assert_ne!(analyzer, cargo);
        assert_eq!(unsafe { libc::getpgid(descendant) }, cargo);
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        let status = scene.wait_for_exit();
        assert!(status.success(), "SIGTERM: {status}\n{}", scene.log());
        assert!(!group_exists(analyzer), "rust-analyzer survived SIGTERM");
        assert!(!group_exists(cargo), "Cargo group survived SIGTERM");
        assert!(!group_exists(metadata), "Cargo metadata survived SIGTERM");
        assert!(!group_exists(test), "Cargo test group survived SIGTERM");
        assert_eq!(unsafe { libc::kill(test_binary, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        assert_eq!(unsafe { libc::kill(descendant, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        let log = fs::read_to_string(project.join("rust-analyzer.jsonl")).unwrap();
        assert!(log.contains("\"shutdown\""));
        assert_eq!(log.contains("\"exit\""), !forced);
    }
}

#[test]
fn signal_quit_reaps_the_tailwind_secondary_process_group() {
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    assert!(
        sample
            .join("node_modules/.bin/vscode-css-language-server")
            .is_file(),
        "Run fixtures/web-sample/prepare.sh first"
    );
    let staging = tempfile::tempdir().unwrap();
    let root = staging.path().join("tailwind");
    assert!(
        Command::new("/bin/cp")
            .arg("-R")
            .arg(&sample)
            .arg(&root)
            .status()
            .unwrap()
            .success()
    );
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tempest-ui/src/web_lsp/fake-web-server.py");
    fs::copy(
        fake,
        root.join("node_modules/.bin/tailwindcss-language-server"),
    )
    .unwrap();
    fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();

    let mut scene = Scene::start_fixture("web-css-completion-live", &root);
    scene.wait_ready();
    let deadline = Instant::now() + Duration::from_secs(10);
    let group = loop {
        scene.record_groups();
        let group = scene.groups.iter().copied().find(|group| {
            let output = Command::new("/bin/ps")
                .args(["-p", &group.to_string(), "-o", "command="])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).contains("tailwindcss-language-server")
        });
        if let Some(group) = group {
            break group;
        }
        assert!(
            Instant::now() < deadline,
            "Tailwind did not start\n{}",
            scene.log()
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(unsafe { libc::killpg(group, libc::SIGSTOP) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    assert!(
        !group_exists(group),
        "Tailwind group {group} survived SIGTERM"
    );
}

#[test]
fn signal_quit_reaps_the_stylelint_worker_process_group() {
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    assert!(
        fixture.join("node_modules/.bin/stylelint").is_file()
            && fixture.join(".stylelintrc.json").is_file()
            && fixture.join("styles/app.css").is_file(),
        "Stylelint fixture is missing: run fixtures/web-sample/prepare.sh"
    );
    let mut scene = Scene::start_fixture("web-stylelint-live", &fixture);
    scene.wait_ready();
    let pid = scene
        .log()
        .lines()
        .find_map(|line| {
            line.strip_prefix("tempest-scene-stylelint-worker pid=")?
                .parse::<i32>()
                .ok()
        })
        .expect("live scene must report the Stylelint worker PID");
    let group = unsafe { libc::getpgid(pid) };
    assert_eq!(group, pid, "Stylelint must lead its own process group");
    scene.record_groups();
    assert!(
        scene.groups.contains(&group),
        "Stylelint must belong to this app instance"
    );
    // A stopped worker cannot exit on app EOF alone.
    assert_eq!(unsafe { libc::killpg(group, libc::SIGSTOP) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    let status = scene.wait_for_exit();
    assert!(status.success(), "SIGTERM: {status}\n{}", scene.log());
    assert!(
        !group_exists(group),
        "Stylelint process group {group} survived"
    );
}

#[test]
fn frameworks_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    use tempest_ui::state::scenes::{self, Step};

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    for name in scenes::names()
        .into_iter()
        .filter(|name| name.starts_with("fw-"))
        .filter(|name| *name != "fw-svelte-server-live")
        .filter(|name| *name != "fw-watchers-live")
    {
        let plan = scenes::find(name).unwrap();
        let file = plan
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Frameworks(kind) => Some(kind.file()),
                _ => None,
            })
            .unwrap();
        let fixture = fixtures.join(match name {
            name if name.starts_with("fw-vue-") => "vue-sample",
            name if name.starts_with("fw-angular-") => "angular-sample",
            name if name.starts_with("fw-svelte") => "svelte-sample",
            name if name.starts_with("fw-alias-") || name.starts_with("fw-settings-frameworks") => {
                "alias-sample"
            }
            name if name.starts_with("fw-npm-") => "npm-hints-sample",
            name if name.starts_with("fw-watchers-") => "watchers-sample",
            _ => panic!("unknown framework scene fixture: {name}"),
        });
        let mut scene = Scene::start_fixture(name, &fixture);
        scene.wait_ready();
        let captured = scene
            ._temp
            .path()
            .join(fixture.file_name().unwrap())
            .join(file);
        let contents = fs::read(fixture.join(file)).unwrap();
        assert_eq!(fs::read(&captured).unwrap(), contents, "{name} at ready");
        thread::sleep(Duration::from_secs(1));
        assert_eq!(fs::read(&captured).unwrap(), contents, "{name} after ready");
        assert!(scene.child.try_wait().unwrap().is_none(), "{name} exited");
        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
    }
}

#[test]
fn scopes_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/scopes-sample");
    for name in [
        "scopes-settings",
        "scopes-settings-invalid",
        "scopes-find-picker",
    ] {
        let mut scene = Scene::start_fixture(name, &fixture);
        scene.wait_ready();
        let root = scene._temp.path().join("scopes-sample");
        for file in [".tempest/scopes.json", "src/session/store.ts"] {
            assert_eq!(
                fs::read(root.join(file)).unwrap(),
                fs::read(fixture.join(file)).unwrap(),
                "{name} at ready"
            );
        }
        thread::sleep(Duration::from_secs(1));
        assert!(
            root.join(".tempest/scopes.json").is_file(),
            "{name} after ready"
        );
        assert!(
            root.join("src/session/store.ts").is_file(),
            "{name} after ready"
        );
        assert!(scene.child.try_wait().unwrap().is_none(), "{name} exited");
        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(scene.wait_for_exit().success(), "{name} failed to quit");
    }
}

#[test]
fn signal_quit_reaps_the_framework_language_server_process_group() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let stage = tempfile::tempdir().unwrap();
    let root = stage.path().join("svelte-project");
    let bin = root.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(root.join("src/lib")).unwrap();
    fs::write(
        root.join("src/lib/Counter.svelte"),
        "<h1>Counter</h1>\n<!-- FAKE_ERROR -->\n",
    )
    .unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"svelte":"5"}}"#,
    )
    .unwrap();
    let server = bin.join("svelteserver");
    fs::write(
        &server,
        include_bytes!("../../tempest-ui/src/framework_lsp/fake-framework-server.py"),
    )
    .unwrap();
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
    let node = bin.join("node");
    fs::write(&node, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();

    let mut scene = Scene::start_fixture("fw-svelte-server-live", &root);
    scene.wait_ready();
    scene.record_groups();
    let pid = scene
        .groups
        .iter()
        .copied()
        .find(|pid| {
            let process = Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", "command="])
                .output()
                .unwrap();
            String::from_utf8_lossy(&process.stdout).contains("/node_modules/.bin/svelteserver")
        })
        .expect("the live scene must own a Svelte server process group");
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    assert_eq!(unsafe { libc::killpg(pid, libc::SIGSTOP) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    let status = scene.wait_for_exit();
    assert!(status.success(), "{status}\n{}", scene.log());
    assert!(
        !group_exists(pid),
        "Svelte server group {pid} survived SIGTERM"
    );
}

#[test]
fn sigterm_reaps_a_running_file_watcher_program() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }
    let stage = tempfile::tempdir().unwrap();
    let root = stage.path().join("watchers-project");
    fs::create_dir_all(root.join(".tempest")).unwrap();
    fs::create_dir_all(root.join("styles")).unwrap();
    fs::write(root.join("styles/app.scss"), ".title { color: red; }\n").unwrap();
    fs::write(
        root.join(".tempest/watchers.json"),
        r#"{"watchers":[{
        "name":"Long-running Sass", "files":["**/*.scss"], "program":"/bin/sh", "debounce_ms":0,
        "args":["-c","printf '%s\n' \"$$\" > watcher.pid; exec /bin/sleep 60"]
    }]}"#,
    )
    .unwrap();
    let mut scene = Scene::start_fixture("fw-watchers-live", &root);
    scene.wait_ready();
    let marker = scene._temp.path().join("watchers-project/watcher.pid");
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(text) = fs::read_to_string(&marker)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "watcher pid missing\n{}",
            scene.log()
        );
        thread::sleep(Duration::from_millis(20));
    };
    scene.record_groups();
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    assert!(scene.groups.contains(&pid));
    assert_eq!(unsafe { libc::killpg(pid, libc::SIGSTOP) }, 0);
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    assert!(
        !group_exists(pid),
        "file watcher group {pid} survived SIGTERM"
    );
}

#[test]
fn status_items_live_fixture_and_children_survive_ready_until_sigterm() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none()
        || fs::metadata("/dev/console").unwrap().uid() != unsafe { libc::geteuid() }
    {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/status-items-sample");
    let mut scene = Scene::start_fixture("status-items", &fixture);
    scene.wait_ready();
    let root = scene._temp.path().join("status-items-sample");
    thread::sleep(Duration::from_secs(1));
    for file in [
        ".tempest/run.json",
        ".tempest/watchers.json",
        "styles/app.scss",
    ] {
        assert_eq!(
            fs::read(root.join(file)).unwrap(),
            fs::read(fixture.join(file)).unwrap()
        );
    }
    assert!(scene.child.try_wait().unwrap().is_none());
    let app = scene.child.id() as i32;
    let assertions = Command::new("/usr/bin/pmset")
        .args(["-g", "assertions"])
        .output()
        .unwrap();
    assert!(assertions.status.success());
    assert!(
        String::from_utf8_lossy(&assertions.stdout)
            .lines()
            .any(|line| {
                line.contains(&format!("pid {app}("))
                    && line.contains("PreventUserIdleSystemSleep")
                    && line.contains("Tempest is keeping this Mac awake")
            })
    );
    scene.record_groups();
    let commands: BTreeMap<_, _> = scene
        .groups
        .iter()
        .map(|&group| {
            let output = Command::new("/bin/ps")
                .args(["-ww", "-o", "command=", "-p", &group.to_string()])
                .output()
                .unwrap();
            (group, String::from_utf8(output.stdout).unwrap())
        })
        .collect();
    for expected in [
        "/usr/bin/nc -lk 127.0.0.1 47831",
        "/usr/bin/tail -f /dev/null",
    ] {
        assert!(
            commands.values().any(|command| command.trim() == expected),
            "missing {expected}: {commands:?}"
        );
    }
    assert_eq!(unsafe { libc::kill(app, libc::SIGTERM) }, 0);
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    for group in commands.keys() {
        assert!(
            !group_exists(*group),
            "status items group {group} survived SIGTERM"
        );
    }
}

#[test]
fn sigterm_reaps_the_power_save_port_fixture() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none()
        || fs::metadata("/dev/console").unwrap().uid() != unsafe { libc::geteuid() }
    {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/status-items-sample");
    let mut scene = Scene::start_fixture("perf-power-save", &fixture);
    let app = scene.child.id() as i32;
    let deadline = Instant::now() + Duration::from_secs(30);
    let group = loop {
        let output = Command::new("/bin/ps")
            .args(["-axww", "-o", "ppid=,pgid=,command="])
            .output()
            .unwrap();
        assert!(output.status.success());
        let listing = String::from_utf8_lossy(&output.stdout);
        let mut counts = BTreeMap::new();
        for line in listing.lines() {
            let mut fields = line.split_whitespace();
            let parent = fields.next().and_then(|pid| pid.parse::<i32>().ok());
            let group = fields.next().and_then(|pid| pid.parse::<i32>().ok());
            if let Some(group) = group
                && parent == Some(group)
                && fields.eq(["/usr/bin/nc", "-l", "127.0.0.1", "0"])
            {
                *counts.entry(group).or_insert(0) += 1;
            }
        }
        if let Some(group) = counts.into_iter().find_map(|(group, listeners)| {
            (listeners == 8
                && listing.lines().any(|line| {
                    let mut fields = line.split_whitespace();
                    fields.next().and_then(|pid| pid.parse().ok()) == Some(app)
                        && fields.next().and_then(|pid| pid.parse().ok()) == Some(group)
                }))
            .then_some(group)
        }) {
            break group;
        }
        assert!(
            scene.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "Power Save listener group did not start\n{}",
            scene.log()
        );
        thread::sleep(Duration::from_millis(20));
    };
    scene.record_groups();
    assert!(scene.groups.contains(&group));
    assert_eq!(unsafe { libc::kill(app, libc::SIGTERM) }, 0);
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    assert!(
        !group_exists(group),
        "Power Save listener group {group} survived SIGTERM"
    );
}

#[test]
fn python_scene_roots_outlive_the_ready_line() {
    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    use tempest_ui::state::scenes::{SCENES, Step};

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python-sample");
    assert!(fixture.join("pyproject.toml").is_file());
    assert!(!fixture.join(".venv").exists());
    for entry in SCENES {
        let Some(kind) = entry.steps.iter().find_map(|step| match step {
            Step::Python(kind) => Some(*kind),
            _ => None,
        }) else {
            continue;
        };
        let mut scene = Scene::start_fixture(entry.name, &fixture);
        scene.wait_ready();
        let file = scene._temp.path().join("python-sample").join(kind.file());
        assert_eq!(
            fs::read(&file).unwrap(),
            fs::read(fixture.join(kind.file())).unwrap()
        );
        thread::sleep(Duration::from_secs(1));
        assert!(
            file.is_file(),
            "{}: root disappeared after ready",
            entry.name
        );
        assert!(
            scene.child.try_wait().unwrap().is_none(),
            "{} exited",
            entry.name
        );
        scene.record_groups();
        assert_eq!(
            unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(
            scene.wait_for_exit().success(),
            "{} failed to quit",
            entry.name
        );
    }
}

#[test]
fn signal_quit_reaps_the_python_language_server_process_group() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }

    let stage = tempfile::tempdir().unwrap();
    let root = stage.path().join("python-project");
    let bin = root.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join("main.py"), "value = 42\nFAKE_ERROR\n").unwrap();
    for (name, bytes) in [
        ("python", b"#!/bin/sh\nexit 0\n".as_slice()),
        (
            "basedpyright-langserver",
            include_bytes!("../../tempest-ui/src/python_lsp/fake-python-server.py"),
        ),
        (
            "ruff",
            include_bytes!("../../tempest-ui/src/python_lsp/fake-python-server.py"),
        ),
    ] {
        let binary = bin.join(name);
        fs::write(&binary, bytes).unwrap();
        fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Reuse a trusted live editor route. The alias resolves to the Python file
    // through the normal document open path, outside the seeded capture scenes.
    let route = "web-css-completion-live";
    let target = tempest_ui::state::scenes::find(route)
        .unwrap()
        .steps
        .iter()
        .find_map(|step| match step {
            tempest_ui::state::scenes::Step::Web(kind) => Some(kind.file()),
            _ => None,
        })
        .unwrap();
    let alias = root.join(target);
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    let relative = std::path::Path::new(target)
        .parent()
        .unwrap()
        .components()
        .fold(std::path::PathBuf::new(), |mut relative, _| {
            relative.push("..");
            relative
        });
    symlink(relative.join("main.py"), &alias).unwrap();

    let mut scene = Scene::start_fixture(route, &root);
    let copied = scene._temp.path().join("python-project");
    let deadline = Instant::now() + Duration::from_secs(35);
    let groups = [
        ("traffic.jsonl", "python-pids"),
        ("ruff-traffic.jsonl", "ruff-pids"),
    ]
    .map(|(traffic_file, pid_file)| {
        loop {
            if fs::read_to_string(copied.join(traffic_file)).is_ok_and(|traffic| {
                traffic.contains("\"textDocument/didOpen\"") && traffic.contains("main.py")
            }) && let Ok(record) = fs::read_to_string(copied.join(pid_file))
                && let Ok(pids) = record
                    .split_whitespace()
                    .map(str::parse)
                    .collect::<Result<Vec<i32>, _>>()
                && let Ok(pids) = <[i32; 3]>::try_from(pids)
            {
                break pids;
            }
            assert!(
                scene.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{traffic_file} did not record opening the native editor document\n{}",
                scene.log()
            );
            thread::sleep(Duration::from_millis(20));
        }
    });
    scene.record_groups();
    for pids in groups {
        let group = pids[0];
        assert!(scene.groups.contains(&group));
        for pid in pids {
            assert_eq!(unsafe { libc::getpgid(pid) }, group);
        }
        assert_eq!(unsafe { libc::killpg(group, libc::SIGSTOP) }, 0);
    }
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    let deadline = Instant::now() + Duration::from_secs(3);
    while groups
        .into_iter()
        .flatten()
        .any(|pid| unsafe { libc::kill(pid, 0) } == 0)
    {
        assert!(
            Instant::now() < deadline,
            "A Python language server or a descendant survived SIGTERM: {groups:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(groups.into_iter().all(|pids| !group_exists(pids[0])));
}

#[test]
fn signal_quit_reaps_the_python_debug_group() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var_os("TEMPEST_NATIVE_SCENES").is_none() {
        eprintln!("skipped: set TEMPEST_NATIVE_SCENES=1 in a macOS GUI session");
        return;
    }
    let console = fs::metadata("/dev/console").expect("macOS console device");
    if console.uid() != unsafe { libc::geteuid() } {
        eprintln!("skipped: no foreground macOS GUI session for the current user");
        return;
    }

    let stage = tempfile::tempdir().unwrap();
    let root = stage.path().join("python-debug");
    let file = root.join("src/app/main.py");
    let interpreter = root.join(".venv/bin/python");
    let debugpy = root.join(".venv/lib/python3.12/site-packages/debugpy");
    for dir in [
        file.parent().unwrap(),
        interpreter.parent().unwrap(),
        &debugpy,
        &root.join(".tempest"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(file, "answer = 42\n").unwrap();
    fs::write(debugpy.join("__init__.py"), "").unwrap();
    fs::write(root.join("debugpy-mode"), "normal").unwrap();
    fs::write(root.join(".tempest/run.json"), r#"{"configurations":[{"name":"App","type":"python","script":"src/app/main.py","args":[],"cwd":".","launcher":"interpreter"}]}"#).unwrap();
    fs::write(
        root.join("fake_debugpy_adapter.py"),
        include_bytes!("../../tempest-dap/src/bridge/fake_debugpy_adapter.py"),
    )
    .unwrap();
    fs::write(
        &interpreter,
        include_bytes!("../../tempest-ui/src/python_debug/fake-python.sh"),
    )
    .unwrap();
    fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o755)).unwrap();
    for tool in ["basedpyright-langserver", "ruff"] {
        let binary = interpreter.with_file_name(tool);
        fs::write(&binary, b"#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut scene = Scene::start_fixture("python-debug-live", &root);
    let copied = scene._temp.path().join("python-debug");
    let deadline = Instant::now() + Duration::from_secs(35);
    let pids = ["bridge", "adapter", "debuggee"].map(|name| {
        loop {
            if let Ok(record) = fs::read_to_string(copied.join(name))
                && let Ok(pid) = record.trim().parse::<i32>()
            {
                break pid;
            }
            assert!(
                scene.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{name} did not start\n{}",
                scene.log()
            );
            thread::sleep(Duration::from_millis(20));
        }
    });
    scene.record_groups();
    let groups = pids.map(|pid| {
        let group = unsafe { libc::getpgid(pid) };
        assert!(
            group > 1,
            "could not record the process group for PID {pid}"
        );
        group
    });
    assert_eq!(BTreeSet::from(groups).len(), 3, "debug groups: {groups:?}");
    assert_eq!(
        unsafe { libc::kill(scene.child.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(scene.wait_for_exit().success(), "{}", scene.log());
    let deadline = Instant::now() + Duration::from_secs(3);
    for target in pids.into_iter().chain(groups.map(|group| -group)) {
        while unsafe { libc::kill(target, 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "debug process or group {target} survived SIGTERM (PIDs {pids:?}, groups {groups:?})"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            continue;
        }
        let output = Command::new("/bin/ps")
            .args(["-axo", "pid=,pgid=,stat=,comm="])
            .output()
            .unwrap();
        assert!(output.status.success(), "ps failed: {}", output.status);
        let listing = String::from_utf8_lossy(&output.stdout);
        let rows: Vec<_> = listing
            .lines()
            .filter(|line| {
                line.split_whitespace()
                    .nth(usize::from(target < 0))
                    .and_then(|field| field.parse::<i32>().ok())
                    == Some(target.abs())
            })
            .collect();
        assert!(
            target < 0 && error.raw_os_error() == Some(libc::EPERM) && rows.is_empty(),
            "kill({target}, 0) returned {error}. Matching ps rows: {rows:?}"
        );
    }
}
