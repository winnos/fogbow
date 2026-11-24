use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::npmrc::DEFAULT_REGISTRY;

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
