use std::{fs, path::Path};

use serde_json::Value;
use tempfile::TempDir;

pub fn plugin_dir(manifest: &Value) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), manifest);
    dir
}

pub fn write_manifest(root: &Path, manifest: &Value) {
    fs::write(
        root.join("tempest-plugin.json"),
        serde_json::to_vec_pretty(manifest).unwrap(),
    )
    .unwrap();
}
