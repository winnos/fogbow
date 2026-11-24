use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use serde_json::json;
use sha2::{Digest, Sha256};
use tempest_npm::{Hint, HintError, HintRequest, NpmHints, Options};
use tempest_project::TrustStore;

#[path = "npm/installed.rs"]
mod installed;
#[path = "npm/manifest.rs"]
mod manifest;
#[path = "npm/npmrc.rs"]
mod npmrc;
#[path = "npm/service.rs"]
mod service;
#[path = "npm/spec.rs"]
mod spec;

const DEFAULT_REGISTRY: &str = "https://registry.npmjs.org/";

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    options: Options,
    trust: TrustStore,
    now: Arc<AtomicU64>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        let now = Arc::new(AtomicU64::new(10_000));
        let clock = Arc::clone(&now);
        let options = Options {
            cache_dir: temp.path().join("cache"),
            network: false,
            user_npmrc: Some(temp.path().join("user.npmrc")),
            env: Arc::new(|_| None),
            clock: Arc::new(move || {
                SystemTime::UNIX_EPOCH + Duration::from_secs(clock.load(Ordering::Relaxed))
            }),
        };
        let trust = TrustStore::load(temp.path().join("app-support"));
        Self {
            _temp: temp,
            root,
            options,
            trust,
            now,
        }
    }

    fn manifest(&self, relative: &str, source: &str) -> PathBuf {
        let path = self.root.join(relative);
        write(&path, source);
        path
    }

    fn dependency(&self, name: &str, declared: &str) -> PathBuf {
        self.manifest(
            "package.json",
            &json!({ "dependencies": { name: declared } }).to_string(),
        )
    }

    fn user_npmrc(&self, source: &str) {
        write(self.options.user_npmrc.as_ref().unwrap(), source);
    }

    fn service(&self) -> NpmHints {
        NpmHints::new(Options {
            cache_dir: self.options.cache_dir.clone(),
            network: self.options.network,
            user_npmrc: self.options.user_npmrc.clone(),
            env: Arc::clone(&self.options.env),
            clock: Arc::clone(&self.options.clock),
        })
        .unwrap()
    }

    fn hints(&self, manifest: &Path) -> Result<Vec<Hint>, HintError> {
        self.service().hints(
            &HintRequest {
                project_root: &self.root,
                manifest,
            },
            &self.trust,
        )
    }

    fn seed(&self, registry: &str, name: &str, versions: &[&str], tags: &[(&str, &str)]) {
        let digest = format!("{:x}", Sha256::digest(registry));
        let path = self
            .options
            .cache_dir
            .join(&digest[..16])
            .join(format!("{}.json", name.replace('/', "%2f")));
        let tags = tags
            .iter()
            .copied()
            .collect::<std::collections::BTreeMap<_, _>>();
        write(
            &path,
            &json!({
                "fetched_at": (self.options.clock)(),
                "etag": null,
                "versions": versions,
                "dist_tags": tags,
            })
            .to_string(),
        );
    }
}

fn write(path: &Path, source: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}
