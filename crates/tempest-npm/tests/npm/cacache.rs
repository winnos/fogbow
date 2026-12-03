use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use sha1::Sha1;
use sha2::{Digest, Sha256};
use tempest_npm::{Freshness, Hint, NpmHints, Source};

use super::Fixture;

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/npm-hints-sample/_cacache"
);

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.push((path.clone(), fs::read(path).unwrap()));
        }
    }
    files.sort();
    files
}

fn copy_cache(fixture: &Fixture) -> PathBuf {
    let original = Path::new(SAMPLE);
    let cache = fixture.root.join("_cacache");
    for (file, bytes) in snapshot(original) {
        let path = cache.join(file.strip_prefix(original).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    cache
}

fn bucket(cache: &Path, package: &str) -> PathBuf {
    let hash = format!(
        "{:x}",
        Sha256::digest(format!(
            "make-fetch-happen:request-cache:https://registry.npmjs.org/{package}"
        ))
    );
    cache
        .join("index-v5")
        .join(&hash[..2])
        .join(&hash[2..4])
        .join(&hash[4..])
}

fn hint(fixture: &Fixture, service: &NpmHints, package: &str) -> Hint {
    let manifest = fixture.dependency(package, "^1.0.0");
    let source = fs::read_to_string(&manifest).unwrap();
    fixture.source_hints(service, &manifest, &source).remove(0)
}

#[test]
fn reads_latest_and_versions_from_a_fixture_cache() {
    let fixture = Fixture::new();
    fixture.user_npmrc(&format!(
        "cache={}",
        Path::new(SAMPLE).parent().unwrap().display()
    ));
    let hint = hint(&fixture, &fixture.service(), "@example/scoped");
    assert_eq!(hint.latest.as_deref(), Some("2.0.0"));
    assert_eq!(hint.compatible.as_deref(), Some("1.0.0"));
    assert_eq!(hint.source, Some(Source::NpmCache));
    assert_eq!(
        hint.freshness,
        Freshness::Offline {
            fetched_at: SystemTime::UNIX_EPOCH + Duration::from_millis(1796256000000),
        }
    );
}

#[test]
fn a_scoped_package_key_is_found() {
    let spellings = ["@example%2fscoped", "@example%2Fscoped", "@example/scoped"];
    for spelling in spellings {
        let fixture = Fixture::new();
        let cache = copy_cache(&fixture);
        for removed in spellings.into_iter().filter(|key| *key != spelling) {
            fs::remove_file(bucket(&cache, removed)).unwrap();
        }
        fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
        assert_eq!(
            hint(&fixture, &fixture.service(), "@example/scoped")
                .latest
                .as_deref(),
            Some("2.0.0"),
            "{spelling}"
        );
    }
}

#[test]
fn the_newest_index_line_wins() {
    let fixture = Fixture::new();
    let cache = copy_cache(&fixture);
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    let path = bucket(&cache, "react");
    let mut bytes = fs::read(&path).unwrap();
    let appended = bytes.iter().position(|byte| *byte == b'\t').unwrap();
    let mut entry: serde_json::Value = serde_json::from_slice(&bytes[appended + 1..]).unwrap();
    entry["time"] = serde_json::json!(1796256001000_u64);
    let json = serde_json::to_string(&entry).unwrap();
    bytes.extend(format!("\n{:x}\t{json}\ninvalid", Sha1::digest(json.as_bytes())).as_bytes());
    fs::write(path, bytes).unwrap();
    assert_eq!(
        hint(&fixture, &fixture.service(), "react").fetched_at,
        Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1796256001000))
    );
}

#[test]
fn a_content_file_that_fails_integrity_is_a_miss() {
    let fixture = Fixture::new();
    let cache = copy_cache(&fixture);
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    for (path, mut body) in snapshot(&cache.join("content-v2")) {
        body.push(b' ');
        fs::write(path, body).unwrap();
    }
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_none());
}

#[test]
fn an_unknown_layout_is_a_miss() {
    let fixture = Fixture::new();
    let cache = copy_cache(&fixture);
    fs::rename(cache.join("index-v5"), cache.join("index-v6")).unwrap();
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_none());
}

#[test]
fn the_reader_never_writes() {
    let fixture = Fixture::new();
    let cache = copy_cache(&fixture);
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    let before = snapshot(&cache);
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_some());
    assert_eq!(before, snapshot(&cache));
}

#[test]
fn npmrc_cache_overrides_the_default() {
    let mut fixture = Fixture::new();
    let absent_home = fixture.root.join("home");
    fixture.options.env = std::sync::Arc::new(move |key| {
        (key == "HOME").then(|| absent_home.to_string_lossy().into_owned())
    });
    copy_cache(&fixture);
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_none());
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_some());
}

#[test]
fn a_second_recompute_reads_no_content_file() {
    let fixture = Fixture::new();
    let cache = copy_cache(&fixture);
    fixture.user_npmrc(&format!("cache={}", fixture.root.display()));
    let service = fixture.service();
    assert_eq!(
        hint(&fixture, &service, "react").latest.as_deref(),
        Some("19.1.0")
    );
    fs::remove_dir_all(cache.join("content-v2")).unwrap();
    assert_eq!(
        hint(&fixture, &service, "react").latest.as_deref(),
        Some("19.1.0")
    );
    assert!(hint(&fixture, &fixture.service(), "react").latest.is_none());
}
