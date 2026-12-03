use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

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
        let (directory, file) = package_dir
            .ancestors()
            .take_while(|dir| dir.starts_with(&root))
            .find_map(|dir| {
                ["npm-shrinkwrap.json", "package-lock.json"]
                    .into_iter()
                    .find_map(|name| {
                        let file = dir.join(name).canonicalize().ok()?;
                        file.starts_with(&root).then_some((dir, file))
                    })
            })?;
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
