#![allow(dead_code)]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::OnceLock,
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

// Execution tests reuse these files so macOS checks only their first launch,
// rather than spending every tool deadline checking another new executable.
fn launchers() -> &'static Path {
    static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        const SOURCE: &str = "#!/bin/sh\nexec /bin/sh \"./node_modules/.bin/${0##*/}.sh\" \"$@\"\n";
        let directory = std::env::temp_dir().join("tempest-format-integration-launchers");
        fs::create_dir_all(&directory).unwrap();
        for name in ["eslint", "prettier"] {
            let path = directory.join(name);
            let current = fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
                && fs::read_to_string(&path).is_ok_and(|text| text == SOURCE);
            if !current {
                let partial = path.with_extension(std::process::id().to_string());
                fs::write(&partial, SOURCE).unwrap();
                fs::set_permissions(&partial, fs::Permissions::from_mode(0o755)).unwrap();
                fs::rename(&partial, &path).unwrap();
            }
        }
        directory
    })
}

pub fn script_tool(root: &Path, name: &str, script: &str) -> PathBuf {
    let path = root.join("node_modules/.bin").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path.with_extension("sh"), format!("{script}\n")).unwrap();
    if path.symlink_metadata().is_ok() {
        fs::remove_file(&path).unwrap();
    }
    symlink(launchers().join(name), &path).unwrap();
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
