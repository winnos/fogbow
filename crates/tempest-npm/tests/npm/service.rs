use std::{
    fs,
    sync::{Arc, atomic::Ordering, mpsc},
    time::Duration,
};

use tempest_npm::{
    FetchError, Freshness, Installed, Reason, Request, Response, Transport, TransportError,
};

use super::{
    DEFAULT_REGISTRY, Fixture,
    support::{Fake, Step, WAIT, packument, reply},
};

#[test]
fn network_off_never_calls_the_transport() {
    let fixture = Fixture::new();
    fixture.user_npmrc("registry=https://offline.example.test/");
    let manifest = fixture.dependency("pkg", "^1");
    let fake = Arc::new(Fake::new([]));
    let service = fixture.service_with(false, fake.clone());
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Missing);
    assert_eq!(hints[0].latest, None);
    assert_eq!(fs::read_dir(&fixture.options.cache_dir).unwrap().count(), 0);
    assert!(fake.seen.lock().unwrap().is_empty());
    assert_eq!(Arc::strong_count(&fake), 1);
    assert!(matches!(
        service.updates().try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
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
    let fake = Arc::new(Fake::new([]));
    let service = fixture.service_with(true, fake.clone());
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
        let hints = fixture.hints_with(&service, &manifest).unwrap();
        assert_eq!(
            hints[0].freshness,
            Freshness::Unavailable(Reason::InvalidName),
            "{name}"
        );
        assert_eq!(hints[0].latest, None, "{name}");
    }
    assert!(fake.seen.lock().unwrap().is_empty());
    assert!(service.updates().try_recv().is_err());
}

#[test]
fn hints_return_while_the_transport_is_blocked() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    let (step, gate) = Step::blocked(packument());
    let service = fixture.service_with(true, Arc::new(Fake::new([step])));
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    gate.entered.recv_timeout(WAIT).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Missing);
    assert!(service.updates().try_recv().is_err());
    gate.release.send(()).unwrap();
    fixture.update(&service).result.unwrap();
}

#[test]
fn uncached_package_is_missing_then_filled_after_an_update() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    let service = fixture.service_with(true, Arc::new(Fake::new([Step::Reply(packument())])));
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Missing);
    assert_eq!(hints[0].latest, None);
    let update = fixture.update(&service);
    assert_eq!(update.name, "pkg");
    update.result.unwrap();
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Fresh);
    assert_eq!(hints[0].latest.as_deref(), Some("2.0.0"));
}

#[test]
fn transport_failure_keeps_the_cache_and_reports_offline() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    fixture.seed(DEFAULT_REGISTRY, "pkg", &["1.2.3"], &[("latest", "1.2.3")]);
    let fetched_at = (fixture.options.clock)();
    fixture.now.fetch_add(3600, Ordering::Relaxed);
    let service = fixture.service_with(
        true,
        Arc::new(Fake::new([Step::Fail(TransportError::Timeout)])),
    );
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Stale);
    assert!(matches!(
        fixture.update(&service).result,
        Err(FetchError::Transport(TransportError::Timeout))
    ));
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].freshness, Freshness::Offline { fetched_at });
    assert_eq!(hints[0].latest.as_deref(), Some("1.2.3"));
    assert_eq!(hints[0].compatible.as_deref(), Some("1.2.3"));
}

#[test]
fn in_flight_package_is_not_fetched_twice() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    let (step, gate) = Step::blocked(packument());
    let fake = Arc::new(Fake::new([step]));
    let service = fixture.service_with(true, fake.clone());
    fixture.hints_with(&service, &manifest).unwrap();
    gate.entered.recv_timeout(WAIT).unwrap();
    for _ in 0..8 {
        fixture.hints_with(&service, &manifest).unwrap();
    }
    gate.release.send(()).unwrap();
    fixture.update(&service).result.unwrap();
    assert!(matches!(
        service.updates().recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    assert_eq!(fake.seen.lock().unwrap().len(), 1);
}

fn unavailable_after_response(status: u16, reason: Reason) {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    let service = fixture.service_with(true, Arc::new(Fake::new([Step::Reply(reply(status))])));
    assert_eq!(
        fixture.hints_with(&service, &manifest).unwrap()[0].freshness,
        Freshness::Missing
    );
    assert!(
        matches!(fixture.update(&service).result, Err(FetchError::Unavailable(found)) if found == reason)
    );
    assert_eq!(
        fixture.hints_with(&service, &manifest).unwrap()[0].freshness,
        Freshness::Unavailable(reason)
    );
}

#[test]
fn not_found_package_is_unavailable() {
    unavailable_after_response(404, Reason::NotFound);
}

#[test]
fn unauthorized_response_is_unavailable() {
    unavailable_after_response(401, Reason::Unauthorized);
    unavailable_after_response(403, Reason::Unauthorized);
}

#[test]
fn latest_and_compatible_come_from_the_packument() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("alias", "npm:pkg@^1");
    let fake = Arc::new(Fake::new([Step::Reply(packument())]));
    let service = fixture.service_with(true, fake.clone());
    fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(fixture.update(&service).name, "alias");
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].latest.as_deref(), Some("2.0.0"));
    assert_eq!(hints[0].compatible.as_deref(), Some("1.8.0"));
    assert_eq!(
        fake.seen.lock().unwrap()[0].url,
        format!("{DEFAULT_REGISTRY}pkg")
    );
    let manifest = fixture.dependency("pkg", "beta");
    let hints = fixture.hints_with(&service, &manifest).unwrap();
    assert_eq!(hints[0].compatible.as_deref(), Some("2.0.0-beta.1"));
    assert_eq!(fake.seen.lock().unwrap().len(), 1);
}

#[test]
fn dropping_the_service_stops_the_workers() {
    struct IdleTransport(mpsc::Sender<()>);
    impl Transport for IdleTransport {
        fn get(&self, _: &Request) -> Result<Response, TransportError> {
            panic!("Idle workers should never request a package");
        }
    }
    impl Drop for IdleTransport {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
        }
    }

    let fixture = Fixture::new();
    let (notify, dropped) = mpsc::channel();
    let transport = Arc::new(IdleTransport(notify));
    let service = fixture.service_with(true, transport.clone());
    assert_eq!(Arc::strong_count(&transport), 5);
    drop(transport);
    assert!(dropped.try_recv().is_err());
    drop(service);
    dropped.recv_timeout(WAIT).unwrap();
}

#[test]
fn refresh_backoff_expires_and_caps_at_one_hour() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1");
    fixture.seed(DEFAULT_REGISTRY, "pkg", &["1.2.3"], &[("latest", "1.2.3")]);
    let fetched_at = (fixture.options.clock)();
    fixture.now.fetch_add(3600, Ordering::Relaxed);

    let delays = [60, 120, 240, 480, 960, 1920, 3600, 3600];
    let (last_step, gate) = Step::blocked(packument());
    let fake = Arc::new(Fake::new(
        [Step::Fail(TransportError::Timeout), Step::Reply(reply(404))]
            .into_iter()
            .chain((2..delays.len()).map(|_| Step::Fail(TransportError::Timeout)))
            .chain([last_step]),
    ));
    let service = fixture.service_with(true, fake.clone());
    let freshness = || {
        fixture
            .hints_with(&service, &manifest)
            .unwrap()
            .remove(0)
            .freshness
    };

    assert_eq!(freshness(), Freshness::Stale);
    for (index, delay) in delays.into_iter().enumerate() {
        let update = fixture.update(&service);
        let failed = if index == 1 {
            assert!(matches!(
                update.result,
                Err(FetchError::Unavailable(Reason::NotFound))
            ));
            Freshness::Unavailable(Reason::NotFound)
        } else {
            assert!(matches!(
                update.result,
                Err(FetchError::Transport(TransportError::Timeout))
            ));
            Freshness::Offline { fetched_at }
        };
        fixture.now.fetch_add(delay - 1, Ordering::Relaxed);
        assert_eq!(freshness(), failed);
        assert_eq!(fake.seen.lock().unwrap().len(), index + 1);
        fixture.now.fetch_add(1, Ordering::Relaxed);
        assert_eq!(freshness(), Freshness::Stale);
    }

    gate.entered.recv_timeout(WAIT).unwrap();
    for _ in 0..4 {
        assert_eq!(freshness(), Freshness::Stale);
    }
    gate.release.send(()).unwrap();
    fixture.update(&service).result.unwrap();
    assert_eq!(freshness(), Freshness::Fresh);
    assert_eq!(fake.seen.lock().unwrap().len(), delays.len() + 1);
}
