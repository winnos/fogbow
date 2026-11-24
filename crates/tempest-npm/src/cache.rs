use std::{
    collections::BTreeMap,
    fs, io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempest_project::atomic;

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct CacheEntry {
    pub(crate) fetched_at: SystemTime,
    pub(crate) etag: Option<String>,
    pub(crate) versions: Vec<String>,
    pub(crate) dist_tags: BTreeMap<String, String>,
}

pub(crate) struct Cache {
    directory: PathBuf,
    clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
}

impl Cache {
    pub(crate) fn new(
        directory: PathBuf,
        clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    ) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        Ok(Self { directory, clock })
    }

    pub(crate) fn read(&self, registry: &str, name: &str) -> Option<CacheEntry> {
        let bytes = fs::read(self.path(registry, name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn path(&self, registry: &str, name: &str) -> PathBuf {
        let digest = format!("{:x}", Sha256::digest(registry.as_bytes()));
        self.directory
            .join(&digest[..16])
            .join(format!("{}.json", name.replace('/', "%2f")))
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Refresh writes entries in W6b"))]
    pub(crate) fn write(&self, registry: &str, name: &str, entry: &CacheEntry) -> io::Result<()> {
        let path = self.path(registry, name);
        let bucket = path
            .parent()
            .expect("Cache entries have a registry directory");
        fs::create_dir_all(bucket)?;
        atomic::write(&path, &serde_json::to_vec(entry)?)
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Online freshness is used in W6b")
    )]
    pub(crate) fn is_fresh(&self, entry: &CacheEntry) -> bool {
        (self.clock)()
            .duration_since(entry.fetched_at)
            .unwrap_or_default()
            < Duration::from_secs(3600)
    }
}

#[cfg(test)]
#[path = "../tests/npm/cache.rs"]
mod tests;
