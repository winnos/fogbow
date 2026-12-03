use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempest_run::{PackageManager, detect_package_manager};

use crate::cacache::read_bounded;

/// A snapshot of the npm lockfile governing a package directory.
pub struct Lockfile {
    directory: PathBuf,
    pub(crate) hash: String,
    packages: HashMap<String, LockedPackage>,
    dependencies: HashMap<String, LockedPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contents {
    lockfile_version: u8,
    #[serde(default)]
    packages: HashMap<String, LockedPackage>,
    #[serde(default)]
    dependencies: HashMap<String, LockedPackage>,
}

#[derive(Deserialize)]
struct LockedPackage {
    version: Option<String>,
}

impl Lockfile {
    pub fn find(root: &Path, package_dir: &Path) -> Option<Self> {
        let root = root.canonicalize().ok()?;
        let package_dir = package_dir.canonicalize().ok()?;
        let (directory, file) = find_file(&root, &package_dir, &NPM_LOCKS)?;
        let bytes = read_bounded(&file)?;
        let contents: Contents = serde_json::from_slice(&bytes).ok()?;
        let (packages, dependencies) = match contents.lockfile_version {
            1 => (HashMap::new(), contents.dependencies),
            2 | 3 => (contents.packages, HashMap::new()),
            _ => return None,
        };
        Some(Self {
            directory: directory.to_owned(),
            hash: format!("{:x}", Sha256::digest(bytes)),
            packages,
            dependencies,
        })
    }

    /// Snapshot the detected manager's lockfile for an audit. Installed versions
    /// are read separately from npm's lockfile or from node_modules.
    pub fn for_audit(root: &Path, package_dir: &Path) -> Option<Self> {
        let root = root.canonicalize().ok()?;
        let package_dir = package_dir.canonicalize().ok()?;
        let names: &[&str] = match detect_package_manager(&package_dir, &root) {
            PackageManager::Npm => &NPM_LOCKS,
            PackageManager::Pnpm => &["pnpm-lock.yaml"],
            PackageManager::Yarn => &["yarn.lock"],
            PackageManager::Bun => return None,
        };
        let (directory, file) = find_file(&root, &package_dir, names)?;
        let bytes = read_bounded(&file)?;
        Some(Self {
            directory: directory.to_owned(),
            hash: format!("{:x}", Sha256::digest(bytes)),
            packages: HashMap::new(),
            dependencies: HashMap::new(),
        })
    }

    pub(crate) fn version(&self, package_dir: &Path, name: &str) -> Option<String> {
        let entry = package_dir
            .ancestors()
            .map_while(|dir| dir.strip_prefix(&self.directory).ok())
            .find_map(|relative| {
                let entry = relative.join("node_modules").join(name);
                self.packages.get(entry.to_str()?)
            })
            .or_else(|| self.dependencies.get(name))?;
        entry.version.clone()
    }
}

const NPM_LOCKS: [&str; 2] = ["npm-shrinkwrap.json", "package-lock.json"];

fn find_file<'a>(
    root: &Path,
    package_dir: &'a Path,
    names: &[&str],
) -> Option<(&'a Path, PathBuf)> {
    package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| {
            names.iter().find_map(|name| {
                let file = dir.join(name).canonicalize().ok()?;
                file.starts_with(root).then_some((dir, file))
            })
        })
}
