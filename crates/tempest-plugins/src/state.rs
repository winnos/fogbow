use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const STATE_FILE: &str = "state.json";
const LOCK_FILE: &str = "state.lock";
const STATE_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
pub(crate) struct State {
    version: u32,
    pub(crate) plugins: BTreeMap<String, PluginState>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) enabled: Option<bool>,
    // An explicit empty list overrides a bundled plugin's default grants.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) granted: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) crash_disabled: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            plugins: BTreeMap::new(),
        }
    }
}

impl State {
    pub(crate) fn load(directory: &Path) -> Self {
        fn read(path: &Path) -> Option<State> {
            let bytes = fs::read(path).ok()?;
            let json: Value = serde_json::from_slice(&bytes).ok()?;
            // Struct deserialization also accepts positional arrays.
            let plugins = json.get("plugins")?.as_object()?;
            if plugins.values().any(|entry| !entry.is_object()) {
                return None;
            }
            serde_json::from_value(json).ok()
        }

        read(&directory.join(STATE_FILE))
            .filter(|state| state.version == STATE_VERSION)
            .unwrap_or_default()
    }

    pub(crate) fn write(&self, directory: &Path) -> io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        tempest_project::atomic::write(&directory.join(STATE_FILE), &bytes)
    }
}

pub(crate) fn lock(directory: &Path) -> io::Result<File> {
    fs::create_dir_all(directory)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK_FILE))?;
    lock.lock()?;
    Ok(lock)
}

pub(crate) fn try_lock(directory: &Path) -> Option<File> {
    let lock = OpenOptions::new()
        .write(true)
        .open(directory.join(LOCK_FILE))
        .ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}
