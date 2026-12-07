use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    sync::OnceLock,
};

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        Self {
            _directory: directory,
            root,
            bin,
        }
    }

    fn discover(&self, trusted: bool, settings: &Settings) -> Discovery {
        discover_in(
            &self.root,
            trusted,
            self.bin.as_os_str(),
            settings,
            None,
            None,
            &|| false,
        )
    }

    fn fake_rustup(&self, directory: &Path, script: &str) {
        fs::create_dir_all(directory).unwrap();
        fs::write(self.root.join("probe.sh"), script).unwrap();
        symlink(launcher(), directory.join("rustup")).unwrap();
    }

    fn component(&self) -> PathBuf {
        let path = self.root.join("toolchain with spaces/rust-analyzer");
        fs::create_dir(path.parent().unwrap()).unwrap();
        symlink("/bin/sh", &path).unwrap();
        path
    }
}

// Warm the one executable used by all probes before starting their deadlines.
fn launcher() -> &'static Path {
    static LAUNCHER: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &LAUNCHER.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        let launcher = directory.path().join("rustup-init");
        fs::write(
            &launcher,
            "#!/bin/sh\n[ \"$1\" != warm ] || exit 0\nprintf '%s' \"$0\" > launcher.path\nexec /bin/sh ./probe.sh \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            std::process::Command::new(&launcher)
                .arg("warm")
                .status()
                .unwrap()
                .success()
        );
        (directory, launcher)
    }).1
}

const COMPONENT_PROBE: &str = r#"
    [ "$1" = which ] && [ "$2" = rust-analyzer ] || exit 2
    [ "$RUSTUP_AUTO_INSTALL" = 0 ] || exit 3
    [ "$PATH" = "$PWD/bin" ] || exit 4
    if IFS= read -r ignored; then exit 5; fi
    printf '%s\n' "$PWD/toolchain with spaces/rust-analyzer"
"#;

#[test]
fn rust_discovery_finds_a_path_binary_without_node_or_a_rustup_probe() {
    let fixture = Fixture::new();
    let command = fixture.bin.join(EXECUTABLE);
    symlink("/bin/sh", &command).unwrap();
    fixture.fake_rustup(&fixture.bin, "exit 1");
    assert_eq!(
        crate::web::discover(
            crate::web::ServerKind::Rust,
            &fixture.root,
            true,
            fixture.bin.as_os_str()
        ),
        found(command)
    );
    assert!(!fixture.root.join("launcher.path").exists());
}

#[test]
fn rust_discovery_uses_the_configured_path_without_canonicalizing() {
    let fixture = Fixture::new();
    let command = fixture.component();
    symlink("/bin/sh", fixture.bin.join(EXECUTABLE)).unwrap();
    let settings = Settings {
        path: Some(command.clone()),
        ..Settings::default()
    };
    assert_eq!(fixture.discover(true, &settings), found(command));
}

#[test]
fn rust_discovery_resolves_a_bare_configured_name_at_the_project_root() {
    let fixture = Fixture::new();
    let name = "custom-analyzer";
    let command = fixture.root.join(name);
    symlink("/bin/sh", &command).unwrap();
    symlink("/usr/bin/false", fixture.bin.join(name)).unwrap();
    let settings = Settings {
        path: Some(name.into()),
        ..Settings::default()
    };

    assert_eq!(fixture.discover(true, &settings), found(command));
}

#[test]
fn rust_discovery_reports_a_configured_path_that_is_not_executable() {
    let fixture = Fixture::new();
    let missing = "missing-analyzer";
    symlink("/bin/sh", fixture.bin.join(EXECUTABLE)).unwrap();
    let settings = Settings {
        path: Some(missing.into()),
        ..Settings::default()
    };

    assert_eq!(
        fixture.discover(true, &settings),
        Discovery::NotFound(format!(
            "Configured rust-analyzer path is not an executable file: {missing}"
        ))
    );
}

#[test]
fn rust_discovery_uses_rustup_for_a_symlink_or_hard_link_proxy() {
    for hard_link in [false, true] {
        let fixture = Fixture::new();
        let command = fixture.component();
        fixture.fake_rustup(&fixture.bin, COMPONENT_PROBE);
        let proxy = fixture.bin.join(EXECUTABLE);
        if hard_link {
            fs::remove_file(fixture.bin.join("rustup")).unwrap();
            fs::hard_link(launcher(), fixture.bin.join("rustup")).unwrap();
            fs::hard_link(launcher(), proxy).unwrap();
        } else {
            symlink(launcher(), proxy).unwrap();
        }
        assert_eq!(fixture.discover(true, &Settings::default()), found(command));
    }
}

#[test]
fn rust_discovery_finds_rustup_in_cargo_home_then_home() {
    let fixture = Fixture::new();
    let command = fixture.component();
    let cargo_home = fixture.root.join("cargo");
    let home = fixture.root.join("home");
    fixture.fake_rustup(&home.join(".cargo/bin"), COMPONENT_PROBE);
    fixture.fake_rustup(&cargo_home.join("bin"), COMPONENT_PROBE);
    let discovery = || {
        discover_in(
            &fixture.root,
            true,
            fixture.bin.as_os_str(),
            &Settings::default(),
            Some(&cargo_home),
            Some(&home),
            &|| false,
        )
    };
    assert_eq!(discovery(), found(command.clone()));
    let invoked = || PathBuf::from(fs::read_to_string(fixture.root.join("launcher.path")).unwrap());
    assert_eq!(invoked(), cargo_home.join("bin/rustup"));
    fs::remove_file(cargo_home.join("bin/rustup")).unwrap();
    assert_eq!(discovery(), found(command));
    assert_eq!(invoked(), home.join(".cargo/bin/rustup"));
}

#[test]
fn rust_discovery_requires_trust_before_probing() {
    let fixture = Fixture::new();
    fixture.fake_rustup(&fixture.bin, "printf called > probe-ran");
    assert_eq!(
        fixture.discover(false, &Settings::default()),
        Discovery::NotFound("rust-analyzer requires a trusted folder".into())
    );
    assert!(!fixture.root.join("probe-ran").exists());
}

#[test]
fn rust_discovery_reports_the_install_command_and_the_toolchain_when_known() {
    let fixture = Fixture::new();
    let settings = Settings::default();
    assert_eq!(
        fixture.discover(true, &settings),
        Discovery::NotFound(
            "rust-analyzer is not installed. Run `rustup component add rust-analyzer`".into()
        )
    );
    fixture.fake_rustup(
        &fixture.bin,
        "printf \"%s\\n\" \"error: unknown binary 'rust-analyzer' in toolchain 'stable-aarch64-apple-darwin'\" >&2\nexit 1",
    );
    assert_eq!(
        fixture.discover(true, &settings),
        Discovery::NotFound(
            "rust-analyzer is not installed for stable-aarch64-apple-darwin. Run `rustup component add rust-analyzer --toolchain stable-aarch64-apple-darwin`".into()
        )
    );
}

#[test]
fn rust_discovery_times_out_and_reaps_rustup() {
    let fixture = Fixture::new();
    fixture.fake_rustup(
        &fixture.bin,
        "printf '%s' \"$$\" > probe.pid\nexec /bin/sleep 60",
    );
    assert_eq!(
        fixture.discover(true, &Settings::default()),
        Discovery::NotFound(MISSING.into())
    );
    let pid: libc::pid_t = fs::read_to_string(fixture.root.join("probe.pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "probe {pid} survived");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn rust_configuration_uses_the_analyzer_namespace_and_feature_formats() {
    let settings = Settings::default();
    assert_eq!(
        configuration(&settings, true),
        json!({
            "checkOnSave": true,
            "check": {"command": "check"},
            "cargo": {"features": []},
            "diagnostics": {"enable": true},
        })
    );
    let mut settings = Settings {
        check_command: "clippy".into(),
        features: vec!["serde".into(), "cli".into()],
        ..settings
    };
    assert_eq!(
        super::settings(&settings, false),
        json!({"rust-analyzer": {
            "checkOnSave": false,
            "check": {"command": "clippy"},
            "cargo": {"features": ["serde", "cli"]},
            "diagnostics": {"enable": false},
        }})
    );
    settings.features = vec!["all".into()];
    assert_eq!(configuration(&settings, true)["cargo"]["features"], "all");
}

#[test]
fn rust_linked_manifest_finds_only_deep_crates_inside_the_project() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("project");
    let deep = root.join("backend/crates/x/Cargo.toml");
    for directory in [
        root.clone(),
        root.join("frontend"),
        deep.parent().unwrap().into(),
    ] {
        fs::create_dir_all(directory.join("src")).unwrap();
        fs::write(directory.join("Cargo.toml"), "[package]\nname = 'sample'\n").unwrap();
        fs::write(directory.join("src/lib.rs"), "").unwrap();
    }
    let file = root.join("backend/crates/x/src/lib.rs");
    assert_eq!(linked_manifest(&root, &file), Some(deep.clone()));
    assert_eq!(linked_manifest(&root, &root.join("src/lib.rs")), None);
    assert_eq!(
        linked_manifest(&root, &root.join("frontend/src/lib.rs")),
        None
    );

    let outside = root.with_file_name("outside.rs");
    fs::write(&outside, "").unwrap();
    let link = root.with_file_name("linked-project");
    symlink(&root, &link).unwrap();
    let linked_file = link.join("backend/crates/x/src/lib.rs");
    assert_eq!(linked_manifest(&link, &linked_file), Some(deep));
    assert_eq!(linked_manifest(&root, &outside), None);
}

#[test]
fn rust_linked_manifest_skips_crates_below_an_ancestor_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let nested = root.join("backend/crates/member");
    let source = nested.join("src/lib.rs");
    fs::create_dir_all(nested.join("src")).unwrap();
    fs::write(&source, "").unwrap();
    let manifest = nested.join("Cargo.toml");
    fs::write(&manifest, "[package]\nname = 'member'\n").unwrap();

    let ancestor = root.join("backend/Cargo.toml");
    fs::write(
        &ancestor,
        "[package]\nname = 'parent'\ndescription = '''\n[workspace]\n'''\n",
    )
    .unwrap();
    assert_eq!(linked_manifest(&root, &source), Some(manifest));

    fs::write(
        &ancestor,
        "[ workspace ] # root\nmembers = ['crates/member']\n",
    )
    .unwrap();
    assert_eq!(linked_manifest(&root, &source), None);
}

#[test]
fn rust_linked_manifest_links_a_deep_ancestor_workspace() {
    let fixture = Fixture::new();
    let workspace = fixture.root.join("services/backend/Cargo.toml");
    let member = fixture.root.join("services/backend/crates/a");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::write(&workspace, "[workspace]\nmembers = ['crates/a']\n").unwrap();
    fs::write(member.join("Cargo.toml"), "[package]\nname = 'a'\n").unwrap();
    let file = member.join("src/lib.rs");
    fs::write(&file, "").unwrap();

    assert_eq!(linked_manifest(&fixture.root, &file), Some(workspace));
}

#[test]
fn rust_linked_manifest_prefers_an_independent_nested_workspace_root() {
    let fixture = Fixture::new();
    let outer = fixture.root.join("services/backend");
    let sandbox = outer.join("sandbox");
    fs::create_dir_all(outer.join("src")).unwrap();
    fs::write(outer.join("src/lib.rs"), "").unwrap();
    fs::create_dir_all(sandbox.join("src")).unwrap();
    fs::write(
        outer.join("Cargo.toml"),
        "[package]\nname = 'backend'\nversion = '0.1.0'\n[workspace]\nexclude = ['sandbox']\n",
    )
    .unwrap();
    let manifest = sandbox.join("Cargo.toml");
    fs::write(
        &manifest,
        "[package]\nname = 'sandbox'\nversion = '0.1.0'\n[workspace]\n",
    )
    .unwrap();
    let source = sandbox.join("src/lib.rs");
    fs::write(&source, "").unwrap();

    assert_eq!(linked_manifest(&fixture.root, &source), Some(manifest));
}

#[test]
fn rust_linked_projects_keep_root_and_shallow_manifests() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let root_manifest = root.join("Cargo.toml");
    let shallow = root.join("frontend/Cargo.toml");
    let deep = root.join("backend/crates/x/Cargo.toml");
    for manifest in [&root_manifest, &shallow, &deep] {
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(manifest, "[package]\nname = 'sample'\n").unwrap();
    }
    assert_eq!(discovered_manifests(root), [root_manifest.clone(), shallow]);

    fs::write(&root_manifest, "[workspace]\nmembers = ['frontend']\n").unwrap();
    assert_eq!(discovered_manifests(root), [root_manifest]);
}
