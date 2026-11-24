use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::npmrc::DEFAULT_REGISTRY;
use crate::{
    Freshness, HintRequest, NpmHints, Options, Request, Response, Transport, TransportError,
};

const DEFAULT_BUCKET: &str = "ebf443bbfd931113";

fn cache(directory: PathBuf) -> Cache {
    Cache::new(directory, Arc::new(SystemTime::now)).unwrap()
}

fn entry() -> CacheEntry {
    CacheEntry {
        fetched_at: SystemTime::UNIX_EPOCH + Duration::from_secs(100),
        etag: Some("revision-1".into()),
        versions: vec!["1.2.3".into()],
        dist_tags: BTreeMap::from([("latest".into(), "1.2.3".into())]),
    }
}

#[cfg(unix)]
#[test]
fn cache_directory_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("cache");
    let _cache = cache(directory.clone());
    assert_eq!(
        fs::metadata(directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn entry_holds_only_the_four_documented_fields() {
    let temp = tempfile::tempdir().unwrap();
    let cache = cache(temp.path().to_owned());
    let entry = entry();
    cache.write(DEFAULT_REGISTRY, "pkg", &entry).unwrap();
    let raw = fs::read(temp.path().join(DEFAULT_BUCKET).join("pkg.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "fetched_at": entry.fetched_at,
            "etag": "revision-1",
            "versions": ["1.2.3"],
            "dist_tags": {"latest": "1.2.3"},
        })
    );
    assert_eq!(cache.read(DEFAULT_REGISTRY, "pkg"), Some(entry));
}

#[test]
fn entry_is_keyed_by_registry_so_two_registries_do_not_share_it() {
    let temp = tempfile::tempdir().unwrap();
    let cache = cache(temp.path().to_owned());
    let first = entry();
    let mut second = entry();
    second.etag = Some("revision-2".into());
    let registry = "https://registry.npmjs.org/private/";
    cache.write(DEFAULT_REGISTRY, "pkg", &first).unwrap();
    assert_eq!(cache.read(registry, "pkg"), None);
    cache.write(registry, "pkg", &second).unwrap();
    assert_eq!(cache.read(DEFAULT_REGISTRY, "pkg"), Some(first));
    assert_eq!(cache.read(registry, "pkg"), Some(second));
}

#[test]
fn scoped_package_name_is_encoded_in_the_file_name() {
    let temp = tempfile::tempdir().unwrap();
    let cache = cache(temp.path().to_owned());
    cache
        .write(DEFAULT_REGISTRY, "@scope/pkg", &entry())
        .unwrap();
    assert!(
        temp.path()
            .join(DEFAULT_BUCKET)
            .join("@scope%2fpkg.json")
            .is_file()
    );
}

#[test]
fn entry_is_fresh_for_one_hour_then_stale() {
    let temp = tempfile::tempdir().unwrap();
    let entry = entry();
    let now = Arc::new(AtomicU64::new(3699));
    let clock = Arc::clone(&now);
    let cache = Cache::new(
        temp.path().to_owned(),
        Arc::new(move || {
            SystemTime::UNIX_EPOCH + Duration::from_secs(clock.load(Ordering::Relaxed))
        }),
    )
    .unwrap();
    assert!(cache.is_fresh(&entry));
    now.fetch_add(1, Ordering::Relaxed);
    assert!(!cache.is_fresh(&entry));
}

#[test]
fn corrupt_entry_is_treated_as_missing() {
    let temp = tempfile::tempdir().unwrap();
    let cache = cache(temp.path().to_owned());
    cache.write(DEFAULT_REGISTRY, "pkg", &entry()).unwrap();
    fs::write(temp.path().join(DEFAULT_BUCKET).join("pkg.json"), "{broken").unwrap();
    assert_eq!(cache.read(DEFAULT_REGISTRY, "pkg"), None);
}

#[derive(Default)]
struct NotModified {
    validators: std::sync::Mutex<Vec<String>>,
}

impl Transport for NotModified {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        self.validators.lock().unwrap().extend(
            request
                .headers
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case("if-none-match"))
                .map(|(_, value)| value.as_str().to_owned()),
        );
        Ok(Response {
            status: 304,
            headers: vec![],
            body: vec![],
        })
    }
}

fn revalidate_stale() -> (Vec<String>, CacheEntry) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let manifest = root.join("package.json");
    fs::write(&manifest, r#"{"dependencies":{"pkg":"^1"}}"#).unwrap();
    let request = HintRequest {
        project_root: &root,
        manifest: &manifest,
    };
    let trust = tempest_project::TrustStore::load(temp.path().join("trust"));
    let directory = temp.path().join("registry-cache");
    let now = Arc::new(AtomicU64::new(3700));
    let clock =
        Arc::new(move || SystemTime::UNIX_EPOCH + Duration::from_secs(now.load(Ordering::Relaxed)));
    let cache = Cache::new(directory.clone(), clock.clone()).unwrap();
    cache.write(DEFAULT_REGISTRY, "pkg", &entry()).unwrap();
    let transport = Arc::new(NotModified::default());
    let service = NpmHints::new(
        Options {
            cache_dir: directory,
            network: true,
            user_npmrc: None,
            env: Arc::new(|_| None),
            clock,
        },
        transport.clone(),
    )
    .unwrap();
    assert_eq!(
        service.hints(&request, &trust).unwrap()[0].freshness,
        Freshness::Stale
    );
    service
        .updates()
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .result
        .unwrap();
    assert_eq!(
        service.hints(&request, &trust).unwrap()[0].freshness,
        Freshness::Fresh
    );
    let validators = transport.validators.lock().unwrap().clone();
    (validators, cache.read(DEFAULT_REGISTRY, "pkg").unwrap())
}

#[test]
fn stale_entry_revalidates_with_if_none_match() {
    let (validators, _) = revalidate_stale();
    assert_eq!(validators, ["revision-1"]);
}

#[test]
fn not_modified_refreshes_fetched_at_and_keeps_the_versions() {
    let (_, updated) = revalidate_stale();
    let mut expected = entry();
    expected.fetched_at = SystemTime::UNIX_EPOCH + Duration::from_secs(3700);
    assert_eq!(updated, expected);
}
