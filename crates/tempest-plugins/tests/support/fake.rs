use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::{plugin_manifest, write_manifest};

pub fn install(dir: &Path, id: &str, manifest_overrides: Value, scenario: Value) -> PathBuf {
    let root = dir.join(id);
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::hard_link(dispatcher(), root.join("bin/plugin")).unwrap();

    let mut manifest = plugin_manifest(id);
    manifest["main"] = json!({ "command": "bin/plugin", "args": [] });
    manifest["contributes"] = json!({
        "commands": [{ "id": format!("{id}.run"), "title": "Run" }]
    });
    manifest
        .as_object_mut()
        .unwrap()
        .extend(manifest_overrides.as_object().unwrap().clone());
    write_manifest(&root, &manifest);
    fs::write(
        root.join("scenario.json"),
        serde_json::to_vec_pretty(&scenario).unwrap(),
    )
    .unwrap();
    root
}

fn dispatcher() -> &'static Path {
    static WARM: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &WARM
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("dispatcher");
            let fake = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/plugins/fake_plugin.py"
            )
            .replace('\'', "'\\''");
            let notifications = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/notification_peer.py"
            )
            .replace('\'', "'\\''");
            let shim = format!(
                r#"#!/bin/sh
if [ "$1" = --warm-dispatcher ]; then
    printf 'group %s\n' "$$" > "$2"
    exec /usr/bin/true
fi
if [ "$1" = --notifications ]; then
    exec /usr/bin/python3 '{notifications}' "$(dirname "$0")/.." '{fake}'
fi
exec /usr/bin/python3 '{fake}' "$(dirname "$0")/.."
"#
            );
            fs::write(&path, shim).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
            let marker = dir.path().join("warm.pid");
            let status = Command::new(&path)
                .arg("--warm-dispatcher")
                .arg(&marker)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            assert!(fs::read_to_string(marker).unwrap().starts_with("group "));
            (dir, path)
        })
        .1
}
