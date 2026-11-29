//! Root package install freshness and per-project notice state.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempest_project::{atomic, path_key};

use crate::{Detected, PackageManager, YarnFlavor};

const MANIFEST: &str = "package.json";
const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";
const DEPENDENCY_KEYS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
    "overrides",
    "resolutions",
    "pnpm",
    "workspaces",
    "packageManager",
];
const INSTALL_KEYS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

pub const SLACK: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Freshness {
    Fresh,
    Stale(Reason),
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    MissingModules,
    MissingMarker,
    ManifestChanged,
    LockfileChanged,
}

// Match the lockfile precedence used for manager detection.
fn lockfiles(manager: PackageManager) -> &'static [&'static str] {
    match manager {
        PackageManager::Npm => &["package-lock.json", "npm-shrinkwrap.json"],
        PackageManager::Pnpm => &["pnpm-lock.yaml"],
        PackageManager::Yarn => &["yarn.lock"],
        PackageManager::Bun => &["bun.lock", "bun.lockb"],
    }
}

/// Root inputs for the detected manager. When no lockfile exists, include the
/// primary lockfile's path so its absence is represented in the fingerprint.
pub fn inputs(root: &Path, detected: Detected) -> Vec<PathBuf> {
    let candidates = lockfiles(detected.manager);
    let lockfile = candidates
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| root.join(candidates[0]));
    let mut paths = vec![root.join(MANIFEST), lockfile];
    if detected.manager == PackageManager::Pnpm {
        paths.push(root.join(PNPM_WORKSPACE));
    }
    paths
}

/// Whether a change can affect root install inputs or package manager detection.
pub fn is_input(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let Some(name) = relative.to_str() else {
        return false;
    };
    matches!(name, MANIFEST | PNPM_WORKSPACE)
        || [
            PackageManager::Npm,
            PackageManager::Pnpm,
            PackageManager::Yarn,
            PackageManager::Bun,
        ]
        .into_iter()
        .any(|manager| lockfiles(manager).contains(&name))
}

/// Compare installation markers with the newest root input by modification time.
/// A root that declares nothing to install is fresh, because no manager writes
/// `node_modules` or an install marker for it.
pub fn freshness(root: &Path, detected: Detected) -> Freshness {
    if !root.join(MANIFEST).is_file() {
        return Freshness::NotApplicable;
    }
    if nothing_to_install(root) {
        return Freshness::Fresh;
    }

    let berry =
        detected.manager == PackageManager::Yarn && detected.yarn == Some(YarnFlavor::Berry);
    if !berry && !root.join("node_modules").is_dir() {
        return Freshness::Stale(Reason::MissingModules);
    }
    let marker = match detected.manager {
        PackageManager::Npm => "node_modules/.package-lock.json",
        PackageManager::Pnpm => "node_modules/.modules.yaml",
        PackageManager::Yarn if berry => ".yarn/install-state.gz",
        PackageManager::Yarn => "node_modules/.yarn-integrity",
        PackageManager::Bun => return Freshness::Fresh,
    };
    let Some(marker_time) = modified(&root.join(marker)) else {
        return Freshness::Stale(Reason::MissingMarker);
    };

    let mut newest = None;
    for path in inputs(root, detected) {
        if let Some(time) = modified(&path)
            && time
                .duration_since(marker_time)
                .is_ok_and(|age| age > SLACK)
            && newest.is_none_or(|(previous, _)| time > previous)
        {
            let reason = if path.ends_with(MANIFEST) {
                Reason::ManifestChanged
            } else {
                Reason::LockfileChanged
            };
            newest = Some((time, reason));
        }
    }
    newest.map_or(Freshness::Fresh, |(_, reason)| Freshness::Stale(reason))
}

// An unreadable manifest or a pnpm workspace file counts as something to install.
fn nothing_to_install(root: &Path) -> bool {
    if root.join(PNPM_WORKSPACE).exists() {
        return false;
    }
    let Ok(bytes) = fs::read(root.join(MANIFEST)) else {
        return false;
    };
    let source = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(Value::Object(manifest)) = serde_json::from_slice(source) else {
        return false;
    };
    let workspaces = manifest
        .get("workspaces")
        .map(|value| value.get("packages").unwrap_or(value));
    INSTALL_KEYS
        .iter()
        .filter_map(|key| manifest.get(*key))
        .chain(workspaces)
        .all(|value| match value {
            Value::Null => true,
            Value::Array(items) => items.is_empty(),
            Value::Object(entries) => entries.is_empty(),
            _ => false,
        })
}

fn modified(path: &Path) -> Option<SystemTime> {
    let metadata = path.metadata().ok()?;
    if metadata.is_file() {
        metadata.modified().ok()
    } else {
        None
    }
}

/// Hash the dependency-related manifest fields and the other inputs' full bytes.
pub fn fingerprint(root: &Path, detected: Detected) -> io::Result<String> {
    let mut hasher = Sha256::new();
    for path in inputs(root, detected) {
        let name = path.file_name().expect("install input has a file name");
        hasher.update(name.as_encoded_bytes());
        hasher.update([0]);

        let manifest = name == MANIFEST;
        let mut bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if !manifest && error.kind() == io::ErrorKind::NotFound => {
                hasher.update([0]);
                continue;
            }
            Err(error) => return Err(error),
        };
        if manifest {
            let source = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let mut value: Value = serde_json::from_slice(source)?;
            value
                .as_object_mut()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "package.json must be an object")
                })?
                .retain(|key, _| DEPENDENCY_KEYS.contains(&key.as_str()));
            value.sort_all_objects();
            bytes = serde_json::to_vec(&value)?;
        }

        hasher.update([1]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn install_line(manager: PackageManager) -> &'static str {
    match manager {
        PackageManager::Npm => "npm install",
        PackageManager::Pnpm => "pnpm install",
        PackageManager::Yarn => "yarn install",
        PackageManager::Bun => "bun install",
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct NoticeState {
    pub dismissed: Option<String>,
    pub installed: Option<String>,
}

impl NoticeState {
    pub fn load(app_support: &Path, canonical_root: &Path) -> Self {
        notice_path(app_support, canonical_root)
            .and_then(fs::read)
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::from))
            .unwrap_or_default()
    }

    pub fn save(&self, app_support: &Path, canonical_root: &Path) -> io::Result<()> {
        let path = notice_path(app_support, canonical_root)?;
        fs::create_dir_all(path.parent().expect("notice path has a parent"))?;
        atomic::write(&path, &serde_json::to_vec(self)?)
    }
}

fn notice_path(app_support: &Path, root: &Path) -> io::Result<PathBuf> {
    let key = path_key(&root.canonicalize()?);
    Ok(app_support
        .join("install-notice/v1")
        .join(format!("{key}.json")))
}
