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
        Self::read(&directory.join(STATE_FILE))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn read(path: &Path) -> io::Result<Option<Self>> {
        let bytes = fs::read(path)?;
        Ok(Self::parse(&bytes))
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let json: Value = serde_json::from_slice(bytes).ok()?;
        // Struct deserialization also accepts positional arrays.
        let plugins = json.get("plugins")?.as_object()?;
        if plugins.values().any(|entry| !entry.is_object()) {
            return None;
        }
        let state: Self = serde_json::from_value(json).ok()?;
        (state.version == STATE_VERSION).then_some(state)
    }

    /// The caller holds `state.lock` across the update and this write.
    pub(crate) fn write(&self, directory: &Path) -> io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        let path = directory.join(STATE_FILE);
        match Self::read(&path) {
            Ok(Some(_)) => {}
            Ok(None) => {
                let mut index = 1;
                loop {
                    let aside = directory.join(format!("{STATE_FILE}.unreadable-{index}"));
                    match aside.symlink_metadata() {
                        Ok(_) => index += 1,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            fs::rename(&path, aside)?;
                            break;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        tempest_project::atomic::write(&path, &bytes)
    }
}

pub(crate) fn lock(directory: &Path) -> io::Result<File> {
    let lock = open_lock(directory)?;
    lock.lock()?;
    Ok(lock)
}

fn open_lock(directory: &Path) -> io::Result<File> {
    fs::create_dir_all(directory)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK_FILE))
}

#[cfg(unix)]
pub(crate) fn lock_until_cancelled(
    directory: &Path,
    cancelled: impl Fn() -> bool,
) -> io::Result<Option<File>> {
    if cancelled() {
        return Ok(None);
    }
    let lock = open_lock(directory)?;
    while !cancelled() {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(lock)),
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Err(fs::TryLockError::WouldBlock) => {
                // A stopped supervisor must not leave a blocking task waiting for an installer.
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    Ok(None)
}

pub(crate) fn try_lock(directory: &Path) -> Option<File> {
    let lock = OpenOptions::new()
        .write(true)
        .open(directory.join(LOCK_FILE))
        .ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}
