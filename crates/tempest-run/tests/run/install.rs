use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tempest_process::find_executable;
use tempest_project::path_key;
use tempest_run::{
    Detected, PackageManager, YarnFlavor, detect,
    install::{
        Freshness, NoticeState, Reason, fingerprint, freshness, inputs, install_line, is_input,
    },
};

const MANIFEST: &str = r#"{"dependencies":{"example":"1.0.0"}}"#;
const MANAGERS: [Detected; 3] = [
    Detected {
        manager: PackageManager::Npm,
        yarn: None,
    },
    Detected {
        manager: PackageManager::Pnpm,
        yarn: None,
    },
    Detected {
        manager: PackageManager::Yarn,
        yarn: Some(YarnFlavor::Classic),
    },
];
const BERRY: Detected = Detected {
    manager: PackageManager::Yarn,
    yarn: Some(YarnFlavor::Berry),
};
const BUN: Detected = Detected {
    manager: PackageManager::Bun,
    yarn: None,
};

struct Project {
    temp: tempfile::TempDir,
    detected: Detected,
    lockfile: &'static str,
    marker: &'static str,
}

impl Project {
    fn new(detected: Detected) -> Self {
        let (lockfile, marker) = match detected.manager {
            PackageManager::Npm => ("package-lock.json", "node_modules/.package-lock.json"),
            PackageManager::Pnpm => ("pnpm-lock.yaml", "node_modules/.modules.yaml"),
            PackageManager::Yarn if detected == BERRY => ("yarn.lock", ".yarn/install-state.gz"),
            PackageManager::Yarn => ("yarn.lock", "node_modules/.yarn-integrity"),
            PackageManager::Bun => ("bun.lock", ""),
        };
        let project = Self {
            temp: tempfile::tempdir().unwrap(),
            detected,
            lockfile,
            marker,
        };
        project.write_at("package.json", MANIFEST, 10);
        project.write_at(lockfile, "locked", 9);
        project
    }

    fn root(&self) -> &Path {
        self.temp.path()
    }

    fn write_at(&self, filename: &str, bytes: &str, seconds: u64) {
        let path = self.root().join(filename);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        set_modified(&path, seconds);
    }

    fn mark_at(&self, seconds: u64) {
        self.write_at(self.marker, "installed", seconds);
    }

    fn assert_freshness(&self, expected: Freshness) {
        assert_eq!(
            freshness(self.root(), self.detected),
            expected,
            "{:?}",
            self.detected
        );
    }

    fn fingerprint(&self) -> String {
        fingerprint(self.root(), self.detected).unwrap()
    }
}

fn set_modified(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds))
        .unwrap();
}

#[test]
fn no_root_manifest_is_not_applicable() {
    let project = Project::new(MANAGERS[0]);
    fs::remove_file(project.root().join("package.json")).unwrap();
    project.write_at("packages/child/package.json", MANIFEST, 10);
    project.assert_freshness(Freshness::NotApplicable);
}

#[test]
fn missing_modules_are_stale_for_node_modules_linkers() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        project.assert_freshness(Freshness::Stale(Reason::MissingModules));
    }
}

#[test]
fn missing_marker_is_stale_for_node_modules_linkers() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        fs::create_dir(project.root().join("node_modules")).unwrap();
        project.assert_freshness(Freshness::Stale(Reason::MissingMarker));
    }
}

#[test]
fn newer_manifest_is_stale_for_node_modules_linkers() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        project.mark_at(0);
        project.assert_freshness(Freshness::Stale(Reason::ManifestChanged));
    }
}

#[test]
fn newest_lockfile_is_the_reason_for_staleness() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        project.mark_at(9);
        project.write_at(project.lockfile, "new lock", 19);
        project.assert_freshness(Freshness::Stale(Reason::LockfileChanged));
    }
}

#[test]
fn one_second_older_marker_is_within_slack() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        project.mark_at(9);
        project.assert_freshness(Freshness::Fresh);
    }
}

#[test]
fn slack_is_inclusive_and_ends_at_two_seconds() {
    let project = Project::new(MANAGERS[0]);
    project.mark_at(8);
    project.assert_freshness(Freshness::Fresh);
    project.mark_at(7);
    project.assert_freshness(Freshness::Stale(Reason::ManifestChanged));
}

#[test]
fn newer_marker_is_fresh_for_node_modules_linkers() {
    for detected in MANAGERS {
        let project = Project::new(detected);
        project.mark_at(11);
        project.assert_freshness(Freshness::Fresh);
    }
}

#[test]
fn pnpm_workspace_file_is_an_install_input() {
    let project = Project::new(MANAGERS[1]);
    project.mark_at(11);
    let initial = project.fingerprint();
    project.write_at("pnpm-workspace.yaml", "packages: ['packages/*']", 21);
    let workspace = project.root().join("pnpm-workspace.yaml");
    assert!(inputs(project.root(), project.detected).contains(&workspace));
    assert!(is_input(project.root(), &workspace));
    project.assert_freshness(Freshness::Stale(Reason::LockfileChanged));
    assert_ne!(project.fingerprint(), initial);
}

#[test]
fn berry_can_be_fresh_without_node_modules() {
    let project = Project::new(BERRY);
    project.mark_at(11);
    project.assert_freshness(Freshness::Fresh);
}

#[test]
fn berry_install_state_can_be_old_or_missing() {
    let project = Project::new(BERRY);
    project.assert_freshness(Freshness::Stale(Reason::MissingMarker));
    project.mark_at(0);
    project.assert_freshness(Freshness::Stale(Reason::ManifestChanged));
}

#[test]
fn bun_requires_node_modules() {
    Project::new(BUN).assert_freshness(Freshness::Stale(Reason::MissingModules));
}

#[test]
fn bun_ignores_input_mtimes_with_node_modules_present() {
    let project = Project::new(BUN);
    fs::create_dir(project.root().join("node_modules")).unwrap();
    project.write_at("bun.lock", "new lock", 100);
    project.assert_freshness(Freshness::Fresh);
}

#[test]
fn each_dependency_key_contributes_to_the_fingerprint() {
    let project = Project::new(MANAGERS[0]);
    project.write_at("package.json", "{}", 10);
    let initial = project.fingerprint();
    for key in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
        "overrides",
        "resolutions",
        "pnpm",
        "workspaces",
        "packageManager",
    ] {
        let manifest = format!(r#"{{"{key}":"value"}}"#);
        project.write_at("package.json", &manifest, 10);
        assert_ne!(project.fingerprint(), initial, "{key}");
    }
}

#[test]
fn dependency_edits_change_the_fingerprint() {
    let project = Project::new(MANAGERS[0]);
    let initial = project.fingerprint();
    project.write_at("package.json", &MANIFEST.replace("1.0.0", "2.0.0"), 10);
    assert_ne!(project.fingerprint(), initial);
}

#[test]
fn touching_inputs_leaves_the_fingerprint_unchanged() {
    let project = Project::new(MANAGERS[0]);
    project.mark_at(11);
    let initial = project.fingerprint();
    set_modified(&project.root().join("package.json"), 20);
    set_modified(&project.root().join(project.lockfile), 30);
    project.assert_freshness(Freshness::Stale(Reason::LockfileChanged));
    assert_eq!(project.fingerprint(), initial);
}

#[test]
fn scripts_formatting_and_object_order_leave_the_fingerprint_unchanged() {
    let project = Project::new(MANAGERS[0]);
    project.write_at(
        "package.json",
        r#"{"dependencies":{"a":"1","b":"2"},"scripts":{"test":"old"}}"#,
        10,
    );
    let initial = project.fingerprint();
    project.write_at(
        "package.json",
        r#"{
        "scripts": {"test": "new"},
        "dependencies": {"b": "2", "a": "1"}
    }"#,
        20,
    );
    assert_eq!(project.fingerprint(), initial);
}

#[test]
fn lockfile_bytes_are_hashed_as_written() {
    let project = Project::new(MANAGERS[0]);
    let initial = project.fingerprint();
    project.write_at(project.lockfile, "locked\n", 9);
    assert_ne!(project.fingerprint(), initial);
}

#[test]
fn missing_lockfile_differs_from_empty_lockfile() {
    let project = Project::new(MANAGERS[0]);
    fs::remove_file(project.root().join(project.lockfile)).unwrap();
    let missing = project.fingerprint();
    project.write_at(project.lockfile, "", 9);
    assert_ne!(project.fingerprint(), missing);
}

#[test]
fn alternate_npm_and_bun_lockfiles_are_used() {
    for (detected, alternate) in [(MANAGERS[0], "npm-shrinkwrap.json"), (BUN, "bun.lockb")] {
        let project = Project::new(detected);
        fs::remove_file(project.root().join(project.lockfile)).unwrap();
        project.write_at(alternate, "alternate", 30);
        let path = project.root().join(alternate);
        assert!(is_input(project.root(), &path));
        assert_eq!(
            inputs(project.root(), detected),
            [project.root().join("package.json"), path]
        );
        let initial = project.fingerprint();
        project.write_at(alternate, "alternate bytes changed", 30);
        assert_ne!(project.fingerprint(), initial);
    }
}

#[test]
fn only_root_install_inputs_trigger_a_check() {
    let root = Path::new("/project");
    for filename in [
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "pnpm-workspace.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ] {
        assert!(is_input(root, &root.join(filename)), "{filename}");
        assert!(
            !is_input(root, &root.join("packages/child").join(filename)),
            "{filename}"
        );
        assert!(
            !is_input(root, &root.join("node_modules/child").join(filename)),
            "{filename}"
        );
    }
    assert!(!is_input(root, &root.join("README.md")));
    assert!(!is_input(root, Path::new("/other/package.json")));
}

#[test]
fn install_lines_use_each_package_manager() {
    for (manager, line) in [
        (PackageManager::Npm, "npm install"),
        (PackageManager::Pnpm, "pnpm install"),
        (PackageManager::Yarn, "yarn install"),
        (PackageManager::Bun, "bun install"),
    ] {
        assert_eq!(install_line(manager), line);
    }
}

fn state_path(app_support: &Path, project: &Path) -> PathBuf {
    let key = path_key(&project.canonicalize().unwrap());
    app_support
        .join("install-notice/v1")
        .join(format!("{key}.json"))
}

#[test]
fn notice_round_trips_installed_and_dismissed_fingerprints_per_project() {
    let app = tempfile::tempdir().unwrap();
    let first = Project::new(MANAGERS[0]);
    let second = Project::new(MANAGERS[0]);
    let installed = first.fingerprint();
    first.write_at("package.json", &MANIFEST.replace("1.0.0", "2.0.0"), 20);
    let dismissed = first.fingerprint();
    let state = NoticeState {
        installed: Some(installed),
        dismissed: Some(dismissed),
    };
    state.save(app.path(), first.root()).unwrap();
    assert_eq!(NoticeState::load(app.path(), first.root()), state);
    assert_eq!(
        NoticeState::load(app.path(), second.root()),
        NoticeState::default()
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_and_its_target_share_notice_state() {
    let app = tempfile::tempdir().unwrap();
    let project = Project::new(MANAGERS[0]);
    let alias = app.path().join("alias");
    std::os::unix::fs::symlink(project.root(), &alias).unwrap();
    let state = NoticeState {
        dismissed: Some(project.fingerprint()),
        ..NoticeState::default()
    };
    state.save(app.path(), &alias).unwrap();
    assert_eq!(NoticeState::load(app.path(), project.root()), state);
    assert!(state_path(app.path(), project.root()).is_file());
    assert_eq!(
        fs::read_dir(app.path().join("install-notice/v1"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn corrupt_notice_state_loads_as_default() {
    let app = tempfile::tempdir().unwrap();
    let project = Project::new(MANAGERS[0]);
    let path = state_path(app.path(), project.root());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"{").unwrap();
    assert_eq!(
        NoticeState::load(app.path(), project.root()),
        NoticeState::default()
    );
}

#[cfg(unix)]
#[test]
fn saving_notice_state_atomically_replaces_the_file() {
    use std::io::Read;

    let app = tempfile::tempdir().unwrap();
    let project = Project::new(MANAGERS[0]);
    let previous = NoticeState::default();
    previous.save(app.path(), project.root()).unwrap();
    let mut opened = File::open(state_path(app.path(), project.root())).unwrap();
    let next = NoticeState {
        installed: Some(project.fingerprint()),
        ..NoticeState::default()
    };
    next.save(app.path(), project.root()).unwrap();
    let mut old_bytes = Vec::new();
    opened.read_to_end(&mut old_bytes).unwrap();
    assert_eq!(
        serde_json::from_slice::<NoticeState>(&old_bytes).unwrap(),
        previous
    );
    assert_eq!(NoticeState::load(app.path(), project.root()), next);
}

struct Probe {
    temp: tempfile::TempDir,
    root: PathBuf,
    path: std::ffi::OsString,
    executable: PathBuf,
}

impl Probe {
    fn new(tool: &str) -> Option<Self> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let Some(executable) = find_executable(tool.as_ref(), &path) else {
            eprintln!("skipping {tool} install probe: {tool} is absent from PATH");
            return None;
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::create_dir(temp.path().join("home")).unwrap();
        fs::create_dir(temp.path().join("cache")).unwrap();
        let fixture = Self {
            temp,
            root,
            path,
            executable,
        };
        fixture.run(&["--version"]);
        fixture.dependency("dep-a");
        fs::write(
            fixture.root.join("package.json"),
            r#"{
            "name":"offline-probe","private":true,
            "dependencies":{"dep-a":"file:../dep-a"}
        }"#,
        )
        .unwrap();
        Some(fixture)
    }

    fn dependency(&self, name: &str) {
        let path = self.temp.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("package.json"),
            format!(r#"{{"name":"{name}","version":"1.0.0"}}"#),
        )
        .unwrap();
    }

    fn run(&self, args: &[&str]) {
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command
                .args(["-p", "(version 1)(allow default)(deny network*)"])
                .arg(&self.executable);
            command
        };
        #[cfg(not(target_os = "macos"))]
        let mut command = Command::new(&self.executable);
        let cache = self.temp.path().join("cache");
        let output = command
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", &self.path)
            .env("HOME", self.temp.path().join("home"))
            .env("XDG_CACHE_HOME", &cache)
            .env("npm_config_cache", &cache)
            .env("BUN_INSTALL_CACHE_DIR", &cache)
            .env("npm_config_update_notifier", "false")
            .env("DO_NOT_TRACK", "1")
            .output()
            .unwrap();
        eprint!("{}", String::from_utf8_lossy(&output.stdout));
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(
            output.status.success(),
            "{} {args:?}: {}",
            self.executable.display(),
            output.status
        );
    }
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
#[ignore = "offline probe using the locally installed npm"]
fn real_npm_writes_the_hidden_lockfile_last() {
    let Some(project) = Probe::new("npm") else {
        return;
    };
    let install = [
        "install",
        "--offline",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
    ];
    let marker = project.root.join("node_modules/.package-lock.json");
    let lockfile = project.root.join("package-lock.json");
    let manifest = project.root.join("package.json");
    let status = || freshness(&project.root, MANAGERS[0]);
    let check_install = || {
        project.run(&install);
        let marker_time = modified(&marker);
        let lock_time = modified(&lockfile);
        eprintln!("npm hidden lockfile mtime: {marker_time:?}; root lockfile mtime: {lock_time:?}");
        assert!(marker_time >= lock_time);
        assert_eq!(status(), Freshness::Fresh);
    };
    check_install();

    set_modified(&marker, 0);
    set_modified(&lockfile, 0);
    project.dependency("dep-b");
    fs::write(
        &manifest,
        r#"{
        "name":"offline-probe","private":true,
        "dependencies":{"dep-a":"file:../dep-a","dep-b":"file:../dep-b"}
    }"#,
    )
    .unwrap();
    assert_eq!(status(), Freshness::Stale(Reason::ManifestChanged));
    check_install();
}

#[test]
#[ignore = "offline probe using the locally installed Bun"]
fn real_bun_install_marker_probe() {
    let Some(mut project) = Probe::new("bun") else {
        return;
    };
    let install = ["install", "--offline", "--ignore-scripts"];
    let run = |project: &Probe, stage: &str| {
        project.run(&install);
        let detected = detect(&project.root, &project.root);
        assert_eq!(detected.manager, PackageManager::Bun);
        assert_eq!(freshness(&project.root, detected), Freshness::Fresh);

        let mut entries = Vec::new();
        for entry in fs::read_dir(project.root.join("node_modules")).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".") {
                let metadata = entry.metadata().unwrap();
                entries.push((name, metadata.is_dir(), metadata.modified().unwrap()));
            }
        }
        entries.sort_unstable();
        eprintln!("Bun node_modules dot entries (name, directory, mtime) {stage}: {entries:?}");
    };
    run(&project, "after file dependency install");
    run(&project, "after unchanged file dependency install");

    // Bun may reinstall a file: dependency even with unchanged inputs.
    // A workspace-only fixture also exercises a no-op install.
    project.root = project.temp.path().join("workspace");
    let member = project.root.join("packages/dep");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"name":"workspace-dep","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        project.root.join("package.json"),
        r#"{
        "name":"offline-workspace","private":true,"workspaces":["packages/*"],
        "dependencies":{"workspace-dep":"workspace:*"}
    }"#,
    )
    .unwrap();
    run(&project, "after workspace install");
    run(&project, "after no-op workspace install");
}

#[test]
fn a_manifest_with_nothing_to_install_is_fresh_for_every_manager() {
    let all = [MANAGERS[0], MANAGERS[1], MANAGERS[2], BERRY, BUN];
    for manifest in [
        r#"{"name":"empty","scripts":{"build":"tsc"}}"#,
        r#"{"dependencies":{},"devDependencies":{},"optionalDependencies":{},"peerDependencies":{},"workspaces":[]}"#,
        r#"{"workspaces":{"packages":[]},"overrides":{"a":"1"},"packageManager":"npm@10"}"#,
    ] {
        for detected in all {
            let project = Project::new(detected);
            project.write_at("package.json", manifest, 10);
            project.assert_freshness(Freshness::Fresh);
        }
    }
}

#[test]
fn any_declared_dependency_or_workspace_still_needs_modules() {
    for manifest in [
        r#"{"dependencies":{"a":"1"}}"#,
        r#"{"devDependencies":{"a":"1"}}"#,
        r#"{"optionalDependencies":{"a":"1"}}"#,
        r#"{"peerDependencies":{"a":"1"}}"#,
        r#"{"workspaces":["packages/*"]}"#,
        r#"{"workspaces":{"packages":["packages/*"]}}"#,
        "not json",
    ] {
        for detected in MANAGERS {
            let project = Project::new(detected);
            project.write_at("package.json", manifest, 10);
            project.assert_freshness(Freshness::Stale(Reason::MissingModules));
        }
        let project = Project::new(BERRY);
        project.write_at("package.json", manifest, 10);
        project.assert_freshness(Freshness::Stale(Reason::MissingMarker));
    }
}

#[test]
fn a_pnpm_workspace_file_is_something_to_install() {
    let project = Project::new(MANAGERS[1]);
    project.write_at("package.json", "{}", 10);
    project.write_at("pnpm-workspace.yaml", "packages: ['packages/*']", 10);
    project.assert_freshness(Freshness::Stale(Reason::MissingModules));
}
