use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(crate) fn python_environment(root: &Path) -> PathBuf {
    let env = root.join(".venv");
    let bin = env.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(env.join("pyvenv.cfg"), "version = 3.12.0\n").unwrap();
    write_python_tool(&bin, "python", b"#!/bin/sh\nexit 0\n");
    bin
}

pub(crate) fn write_python_tool(bin: &Path, name: &str, script: &[u8]) -> PathBuf {
    let path = bin.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}
