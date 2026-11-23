use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use tempfile::TempDir;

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
    project
}
