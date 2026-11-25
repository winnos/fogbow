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
    runtime().block_on(future)
}

#[cfg(unix)]
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// Serialize test-only Command spawns with the macOS inheritable-fd test.
#[cfg(target_os = "macos")]
pub static SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
pub async fn wait_for_state(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<tempest_plugins::HostEvent>,
    id: &tempest_plugins::PluginId,
    expected: impl Fn(&tempest_plugins::PluginState) -> bool,
) -> tempest_plugins::PluginState {
    use tempest_plugins::HostEvent;
    use tokio::time::timeout;

    timeout(std::time::Duration::from_secs(35), async {
        loop {
            match events
                .recv()
                .await
                .expect("plugin host event channel closed")
            {
                HostEvent::State { plugin, state } if &plugin == id && expected(&state) => {
                    return state;
                }
                HostEvent::State { plugin, state } if &plugin == id => {
                    panic!("unexpected plugin state for {id}: {state:?}");
                }
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for plugin state")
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
