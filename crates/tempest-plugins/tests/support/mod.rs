use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use tempest_plugins::{Source, Store, Version};
use tempfile::TempDir;

#[cfg(unix)]
pub mod children;
#[cfg(unix)]
pub mod fake;

#[cfg(unix)]
pub fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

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

pub struct PluginDirs {
    root: TempDir,
}

impl PluginDirs {
    pub fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    pub fn store(&self) -> Store {
        Store::new(
            self.root.path(),
            Some(self.bundled()),
            Version::parse("0.1.0").unwrap(),
        )
    }

    pub fn installed(&self) -> PathBuf {
        self.store().plugins_dir().join("installed")
    }

    pub fn bundled(&self) -> PathBuf {
        self.root.path().join("bundled")
    }

    pub fn plugin(&self, source: Source, id: &str) -> PathBuf {
        let base = match source {
            Source::User => self.installed(),
            Source::Bundled => self.bundled(),
        };
        let directory = base.join(id);
        fs::create_dir_all(&directory).unwrap();
        write_manifest(&directory, &plugin_manifest(id));
        directory
    }
}

pub fn plugin_manifest(id: &str) -> Value {
    json!({
        "id": id,
        "version": "1.0.0",
        "name": id,
        "engines": { "tempest": "^0.1.0" }
    })
}
