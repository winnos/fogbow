use std::time::{Duration, SystemTime};

use tempest_npm::{
    Lockfile,
    advisories::{Advisory, Report, Store, safe_candidate},
};

use super::Fixture;

fn advisory() -> Advisory {
    Advisory {
        package: "pkg".into(),
        vulnerable_range: "<1.3.0 || >=2.0.0".into(),
        id: "fixture-1".into(),
        severity: "high".into(),
    }
}

fn versions(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).into()).collect()
}

#[test]
fn the_safe_candidate_skips_versions_in_an_advisory_range() {
    let versions = versions(&["1.2.0", "1.3.0", "1.4.0", "2.0.0"]);
    assert_eq!(
        safe_candidate(&versions, "1.2.0", &[&advisory()]).as_deref(),
        Some("1.4.0")
    );
}

#[test]
fn no_report_means_no_candidate() {
    assert!(safe_candidate(&versions(&["1.4.0"]), "1.2.0", &[]).is_none());
}

#[test]
fn prereleases_are_not_candidates() {
    assert!(safe_candidate(&versions(&["2.0.0-beta.1"]), "1.2.0", &[&advisory()]).is_none());
}

const LOCK: &str = r#"{"lockfileVersion":3,"packages":{}}"#;

fn report() -> Report {
    Report::new(
        SystemTime::UNIX_EPOCH + Duration::from_secs(10),
        vec![advisory()],
        [("pkg", "^1")],
    )
}

#[test]
fn a_report_for_another_lockfile_hash_is_ignored() {
    let fixture = Fixture::new();
    fixture.manifest("package-lock.json", LOCK);
    let manifest = fixture.dependency("pkg", "^1");
    let store = Store::new(&fixture.options.cache_dir);
    let lock = Lockfile::find(&fixture.root, &fixture.root).unwrap();
    let report = report();
    store.save(&manifest, &lock, &report).unwrap();
    fixture.manifest("package-lock.json", &format!("{LOCK}\n"));
    let changed = Lockfile::find(&fixture.root, &fixture.root).unwrap();
    assert_eq!(store.load(&manifest, &changed, report.checked_at), None);
}

#[test]
fn the_store_round_trips() {
    let fixture = Fixture::new();
    fixture.manifest("package-lock.json", LOCK);
    let manifest = fixture.dependency("pkg", "^1");
    let lock = Lockfile::find(&fixture.root, &fixture.root).unwrap();
    let store = Store::new(&fixture.options.cache_dir);
    let report = report();
    store.save(&manifest, &lock, &report).unwrap();
    assert_eq!(
        store.load(
            &manifest,
            &lock,
            report.checked_at + Duration::from_secs(7 * 86400)
        ),
        Some(report.clone())
    );
    assert_eq!(
        store.load(
            &manifest,
            &lock,
            report.checked_at + Duration::from_secs(7 * 86400 + 1)
        ),
        None
    );
}

#[test]
fn an_audit_fingerprints_the_selected_package_managers_lockfile() {
    for (manager, name) in [
        ("yarn@4.0.0", "yarn.lock"),
        ("pnpm@10.0.0", "pnpm-lock.yaml"),
    ] {
        let fixture = Fixture::new();
        fixture.manifest("package-lock.json", LOCK);
        fixture.manifest(name, "fixture lockfile");
        let manifest = fixture.manifest(
            "package.json",
            &format!(r#"{{"packageManager":"{manager}","dependencies":{{"pkg":"^1"}}}}"#),
        );
        let store = Store::new(&fixture.options.cache_dir);
        let before = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
        let report = report();
        store.save(&manifest, &before, &report).unwrap();
        fixture.manifest("package-lock.json", &format!("{LOCK}\n"));
        let same = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
        assert_eq!(
            store.load(&manifest, &same, report.checked_at),
            Some(report.clone())
        );
        fixture.manifest(name, "new lockfile");
        let changed = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
        assert_eq!(store.load(&manifest, &changed, report.checked_at), None);
    }
}
