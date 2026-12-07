use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::{cache::CacheEntry, registry::Packument, ureq_transport::BODY_LIMIT};

#[derive(Default)]
pub(crate) struct Cacache {
    summaries: Mutex<HashMap<PathBuf, (IndexEntry, Arc<CacheEntry>)>>,
}

#[derive(Deserialize, Eq, PartialEq)]
struct IndexEntry {
    key: String,
    integrity: Option<String>,
    time: u64,
}

impl Cacache {
    pub(crate) fn read(
        &self,
        cache: &Path,
        registry: &str,
        package: &str,
    ) -> Option<Arc<CacheEntry>> {
        let prefix = format!("make-fetch-happen:request-cache:{registry}");
        let mut spellings = vec![package.replace('/', "%2f")];
        if package.contains('/') {
            spellings.extend([package.replace('/', "%2F"), package.into()]);
        }
        let (bucket, entry) = spellings
            .into_iter()
            .filter_map(|name| index_entry(cache, &format!("{prefix}{name}")))
            .max_by_key(|(_, entry)| entry.time)?;
        let integrity = entry.integrity.as_deref()?;
        let mut summaries = self.summaries.lock().expect("npm cache summaries");
        if let Some((previous, summary)) = summaries.get(&bucket)
            && *previous == entry
        {
            return Some(Arc::clone(summary));
        }
        let (algorithm, encoded) = integrity.split_once('-')?;
        let digest = STANDARD.decode(encoded).ok()?;
        let length = match algorithm {
            "sha1" => 20,
            "sha256" => 32,
            "sha384" => 48,
            "sha512" => 64,
            _ => return None,
        };
        if digest.len() != length {
            return None;
        }
        let content = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = digest_path(&cache.join("content-v2").join(algorithm), &content);
        let body = read_bounded(&path)?;
        let actual = match algorithm {
            "sha1" => Sha1::digest(&body).to_vec(),
            "sha256" => Sha256::digest(&body).to_vec(),
            "sha384" => Sha384::digest(&body).to_vec(),
            _ => Sha512::digest(&body).to_vec(),
        };
        if actual != digest {
            return None;
        }
        let packument: Packument = serde_json::from_slice(&body).ok()?;
        let fetched_at = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(entry.time))?;
        let summary = Arc::new(packument.entry(fetched_at, None));
        summaries.insert(bucket, (entry, Arc::clone(&summary)));
        Some(summary)
    }
}

fn index_entry(cache: &Path, key: &str) -> Option<(PathBuf, IndexEntry)> {
    let hash = format!("{:x}", Sha256::digest(key));
    let bucket = digest_path(&cache.join("index-v5"), &hash);
    let bytes = read_bounded(&bucket)?;
    let entry = bytes.rsplit(|byte| *byte == b'\n').find_map(|line| {
        let separator = line.iter().position(|byte| *byte == b'\t')?;
        let checksum = &line[..separator];
        let json = &line[separator + 1..];
        if checksum != format!("{:x}", Sha1::digest(json)).as_bytes() {
            return None;
        }
        let entry: IndexEntry = serde_json::from_slice(json).ok()?;
        (entry.key == key).then_some(entry)
    })?;
    Some((bucket, entry))
}

fn digest_path(base: &Path, hex: &str) -> PathBuf {
    base.join(&hex[..2]).join(&hex[2..4]).join(&hex[4..])
}

pub(crate) fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > BODY_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(BODY_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= BODY_LIMIT).then_some(bytes)
}
