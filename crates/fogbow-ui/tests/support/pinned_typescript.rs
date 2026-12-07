use super::process_groups::recorded_pids;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

pub(crate) fn pinned_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}

fn launcher() -> PathBuf {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            let launcher = directory.path().join("typescript-language-server");
            fs::write(
                &launcher,
                r#"#!/bin/sh
set -eu
if [ "$1" = --warm-launcher ]; then exit 0; fi
: > "./launches/$$.pid"
if [ -f ./fail-initialize ]; then exit 19; fi
exec ./real-server "$@"
"#,
            )
            .unwrap();
            fs::set_permissions(&launcher, fs::Permissions::from_mode(0o500)).unwrap();
            let status = Command::new(launcher)
                .arg("--warm-launcher")
                .status()
                .unwrap();
            assert!(status.success());
            directory
        })
        .path()
        .join("typescript-language-server")
}

pub(crate) struct Fixture(pub(crate) tempfile::TempDir);

impl Fixture {
    pub(crate) fn new(fail: bool) -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        let root = fixture.0.path();
        let pinned = pinned_fixture();
        let server = pinned.join("node_modules/.bin/typescript-language-server");
        assert!(server.is_file(), "Run fixtures/ts-sample/prepare.sh first");
        fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
        fs::create_dir(root.join("launches")).unwrap();
        symlink(server, root.join("real-server")).unwrap();
        symlink(
            launcher(),
            root.join("node_modules/.bin/typescript-language-server"),
        )
        .unwrap();
        if fail {
            fs::write(root.join("fail-initialize"), "").unwrap();
        }
        fixture
    }

    pub(crate) fn recorded_pids(&self) -> Vec<libc::pid_t> {
        recorded_pids(&self.0.path().join("launches"))
    }
}
