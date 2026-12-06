use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

use tempest_run::{CargoWorkspace, Target, discover_cargo};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new(script: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("cargo project");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let cargo = bin.join("cargo");
        fs::write(&cargo, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _temp: temp,
            root,
            bin,
        }
    }

    fn discover(&self, trusted: bool) -> Result<CargoWorkspace, String> {
        discover_cargo(
            &self.root,
            &self.root.join("Cargo.toml"),
            self.bin.as_os_str(),
            trusted,
            &|| false,
        )
    }
}

#[test]
fn cargo_reads_a_single_crate_and_checks_the_offline_probe_contract() {
    let fixture = Fixture::new(
        r#"
test "$#" = 7
test "$1 $2 $3 $4 $5 $6" = 'metadata --format-version 1 --no-deps --offline --manifest-path'
test "$7" = "$PWD/Cargo.toml"
test "$PWD" = "$(/bin/pwd -P)"
test "$PATH" = "${0%/cargo}"
test "$CARGO_TERM_COLOR" = never
test "$RUSTUP_AUTO_INSTALL" = 0
if read -r line; then exit 1; fi
exec /bin/cat metadata.json
"#,
    );
    fs::write(
        fixture.root.join("metadata.json"),
        include_str!("fixtures/cargo-metadata-single.json")
            .replace("$ROOT", fixture.root.to_str().unwrap()),
    )
    .unwrap();
    let workspace = fixture.discover(true).unwrap();
    assert_eq!(workspace.workspace_root, fixture.root);
    let package = &workspace.packages[0];
    assert_eq!(package.name, "app");
    assert_eq!(package.manifest_path, fixture.root.join("Cargo.toml"));
    assert_eq!(
        package.targets[1].src_path,
        fixture.root.join("src/main.rs")
    );
    assert_eq!(workspace.configurations(&[]).len(), 5);
}

#[test]
fn cargo_reads_a_workspace_and_quotes_all_command_arguments() {
    let fixture = Fixture::new("exec /bin/cat ../metadata.json");
    let link = fixture._temp.path().join("link");
    symlink(&fixture.root, &link).unwrap();
    let member = fixture.root.join("engine");
    fs::create_dir(&member).unwrap();
    fs::write(member.join("Cargo.toml"), "").unwrap();
    fs::write(
        fixture.root.join("metadata.json"),
        include_str!("fixtures/cargo-metadata-workspace.json")
            .replace("$ROOT", link.to_str().unwrap()),
    )
    .unwrap();
    let workspace = discover_cargo(
        &link,
        &link.join("engine/Cargo.toml"),
        fixture.bin.as_os_str(),
        true,
        &|| false,
    )
    .unwrap();
    assert_eq!(workspace.workspace_root, fixture.root);
    assert_eq!(workspace.packages.len(), 2);
    let commands = [
        "cargo run",
        "cargo build",
        "cargo test",
        "cargo check",
        "cargo run -p engine --bin engine",
        "cargo run -p engine --example 'example app'",
        "cargo run -p tools --bin tools",
        "cargo run -p tools --example demo",
    ];
    for (features, suffix) in [
        (vec![], ""),
        (
            vec!["a".into(), "tools/b".into()],
            " --features 'a,tools/b'",
        ),
        (vec!["all".into()], " --all-features"),
    ] {
        let rows = workspace.configurations(&features);
        assert_eq!(rows.len(), commands.len());
        for (row, command) in rows.into_iter().zip(commands) {
            assert_eq!(
                row.target,
                Target::Command {
                    line: format!("{command}{suffix}"),
                    cwd: fixture.root.clone()
                }
            );
        }
    }
}

#[test]
fn cargo_untrusted_project_does_not_spawn() {
    let fixture = Fixture::new("/usr/bin/touch spawned");
    assert!(fixture.discover(false).unwrap_err().contains("Trust"));
    assert!(!fixture.root.join("spawned").exists());
}

#[test]
fn cargo_failure_preserves_the_first_error_after_warnings() {
    let fixture = Fixture::new(
        "printf 'warning: warning\nerror: manifest broken\nerror: later\n' >&2; exit 9",
    );
    assert_eq!(
        fixture.discover(true).unwrap_err(),
        "error: manifest broken"
    );
}

#[test]
fn cargo_refuses_oversized_metadata() {
    let fixture = Fixture::new("exec /bin/dd if=/dev/zero bs=1048576 count=33");
    assert_eq!(
        fixture.discover(true).unwrap_err(),
        "Cargo metadata stdout exceeded 32 MiB"
    );
}

#[test]
fn cargo_timeout_reaps_the_probe() {
    let fixture = Fixture::new("printf '%s' \"$$\" > pid; exec /bin/sleep 60");
    assert_eq!(
        fixture.discover(true).unwrap_err(),
        "Cargo metadata timed out"
    );
    let pid: libc::pid_t = fs::read_to_string(fixture.root.join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}
