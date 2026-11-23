#![allow(dead_code)]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};

use tempfile::TempDir;

pub const REAL_TOOL_TIMEOUT: Duration = Duration::from_secs(60);

pub fn project() -> TempDir {
    tempfile::Builder::new()
        .prefix("Tempest Dự án thử ")
        .tempdir()
        .unwrap()
}

pub fn stub_tool(root: &Path, name: &str, script: &str) -> PathBuf {
    let path = root.join("node_modules/.bin").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path.canonicalize().unwrap()
}

pub fn real_tool_project() -> TempDir {
    let project = project();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    for tool in ["prettier", "eslint"] {
        assert!(
            sample.join("node_modules/.bin").join(tool).is_file(),
            "Run fixtures/ts-sample/prepare.sh (project-local install) first"
        );
    }
    fs::copy(
        sample.join("package.json"),
        project.path().join("package.json"),
    )
    .unwrap();
    symlink(
        sample.join("node_modules").canonicalize().unwrap(),
        project.path().join("node_modules"),
    )
    .unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for entry in fs::read_dir(fixtures).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), project.path().join(entry.file_name())).unwrap();
    }
    project
}

pub fn stub_project() -> (TempDir, PathBuf) {
    let project = project();
    let root = project.path();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"prettier":"3.9.10","eslint":"10.14.0"}}"#,
    )
    .unwrap();
    let node = stub_tool(root, "node", "exit 0");
    let path = node.parent().unwrap().to_owned();
    (project, path)
}
