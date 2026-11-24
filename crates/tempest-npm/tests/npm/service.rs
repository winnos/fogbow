use std::{fs, sync::atomic::Ordering, time::Duration};

use tempest_npm::{Freshness, Installed, Reason};

use super::{DEFAULT_REGISTRY, Fixture};

#[test]
fn network_off_never_calls_the_transport() {
    let fixture = Fixture::new();
    fixture.user_npmrc("registry=https://offline.example.test/");
    let manifest = fixture.dependency("pkg", "^1");
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Missing);
    assert_eq!(hints[0].latest, None);
    assert_eq!(fs::read_dir(&fixture.options.cache_dir).unwrap().count(), 0);
}

#[test]
fn network_off_serves_an_old_entry_as_offline_with_its_age() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    let fetched_at = (fixture.options.clock)();
    fixture.seed(
        DEFAULT_REGISTRY,
        "pkg",
        &["1.8.0", "2.0.0"],
        &[("latest", "2.0.0")],
    );
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].freshness,
        Freshness::Offline { fetched_at }
    );
    fixture
        .now
        .fetch_add(Duration::from_secs(86_400).as_secs(), Ordering::Relaxed);
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Offline { fetched_at });
    assert_eq!(hints[0].latest.as_deref(), Some("2.0.0"));
    assert_eq!(hints[0].compatible.as_deref(), Some("1.8.0"));
}

#[test]
fn traversal_name_reads_nothing_outside_the_root() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("node_modules")).unwrap();
    fixture.manifest("../outside/package.json", r#"{"version":"9.0.0"}"#);
    fixture.manifest("outside/package.json", r#"{"version":"9.0.0"}"#);
    let manifest = fixture.manifest(
        "package.json",
        r#"{"dependencies":{"../../outside":"*", "../outside":"*", "alias":"npm:../outside@*"}} "#,
    );
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints.len(), 3);
    for hint in hints {
        assert_eq!(hint.freshness, Freshness::Unavailable(Reason::InvalidName));
        assert_eq!(hint.installed, Installed::NotInstalled);
        assert!(!hint.upgrade_fix_allowed);
    }
}

#[test]
fn name_with_url_characters_sends_no_request() {
    let fixture = Fixture::new();
    let too_long = "a".repeat(215);
    for name in [
        "pkg%2fother",
        "pkg?query",
        "pkg#fragment",
        "pkg\\other",
        "@scope/pkg/other",
        ".pkg",
        "_pkg",
        "Pkg",
        &too_long,
    ] {
        fixture.seed(DEFAULT_REGISTRY, name, &["1.0.0"], &[("latest", "1.0.0")]);
        let manifest = fixture.dependency(name, "*");
        let hints = fixture.hints(&manifest).unwrap();
        assert_eq!(
            hints[0].freshness,
            Freshness::Unavailable(Reason::InvalidName),
            "{name}"
        );
        assert_eq!(hints[0].latest, None, "{name}");
    }
}
