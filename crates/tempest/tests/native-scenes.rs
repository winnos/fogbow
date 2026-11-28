#![cfg(target_os = "macos")]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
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
        // The scene driver waits for the native window to be active.
        let window = SCENE_WINDOW
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("ts-sample");
        let mut command = Command::new(env!("CARGO_BIN_EXE_tempest"));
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
        let path =
            std::env::join_paths([bin].into_iter().chain(std::env::split_paths(&path))).unwrap();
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
        Some(Self {
            child,
            groups: BTreeSet::new(),
            log,
            runtime,
            _temp: temp,
            _window: window,
        })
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
