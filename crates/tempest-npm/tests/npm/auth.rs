use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::Ordering},
};

use tempest_npm::{FetchError, Freshness, NpmHints, Reason, TransportError};

use super::{
    Fixture,
    support::{Fake, Seen, Step, packument, redirect, reply},
};

const REGISTRY: &str = "https://registry.example.test/team/";
const KEY: &str = "//registry.example.test/team/";

fn test_secret() -> String {
    ["unit", "fixture", "credential"].join("-")
}

fn configured(registry: &str, key: &str) -> Fixture {
    let fixture = Fixture::new();
    fixture.user_npmrc(&format!(
        "registry={registry}\n{key}:_authToken={}",
        test_secret()
    ));
    fixture
}

fn start(fixture: &Fixture, steps: impl IntoIterator<Item = Step>) -> (NpmHints, Arc<Fake>) {
    let fake = Arc::new(Fake::new(steps));
    let service = fixture.service_with(true, fake.clone());
    (service, fake)
}

fn send(registry: &str, key: &str, steps: impl IntoIterator<Item = Step>) -> Arc<Fake> {
    let fixture = configured(registry, key);
    let manifest = fixture.dependency("pkg", "^1");
    let (service, fake) = start(&fixture, steps);
    fixture.hints_with(&service, &manifest).unwrap();
    fixture.update(&service).result.unwrap();
    fake
}

fn assert_bearer(request: &Seen) {
    assert!(
        request
            .header("Authorization")
            .is_some_and(|value| { value == format!("Bearer {}", test_secret()) })
    );
}

#[test]
fn token_is_sent_to_a_url_under_its_key() {
    let fake = send(REGISTRY, KEY, [Step::Reply(packument())]);
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen[0].url, format!("{REGISTRY}pkg"));
    assert_bearer(&seen[0]);
}

#[test]
fn token_is_not_sent_to_another_host() {
    let fake = send(
        "https://other.example.test/team/",
        KEY,
        [Step::Reply(packument())],
    );
    assert!(
        fake.seen.lock().unwrap()[0]
            .header("Authorization")
            .is_none()
    );
}

#[test]
fn token_is_not_sent_outside_its_path_prefix() {
    let fake = send(
        "https://registry.example.test/team-other/",
        KEY,
        [Step::Reply(packument())],
    );
    assert!(
        fake.seen.lock().unwrap()[0]
            .header("Authorization")
            .is_none()
    );
}

#[test]
fn host_prefix_lookalike_does_not_match() {
    let fake = send(
        "https://registry.example.test.evil.test/team/",
        "//registry.example.test/",
        [Step::Reply(packument())],
    );
    assert!(
        fake.seen.lock().unwrap()[0]
            .header("Authorization")
            .is_none()
    );
}

fn assert_unavailable(fixture: &Fixture, reason: Reason) {
    let manifest = fixture.dependency("pkg", "^1");
    let (service, fake) = start(fixture, []);
    assert_eq!(
        fixture.hints_with(&service, &manifest).unwrap()[0].freshness,
        Freshness::Unavailable(reason)
    );
    assert!(service.updates().try_recv().is_err());
    assert!(fake.seen.lock().unwrap().is_empty());
}

#[test]
fn http_registry_with_a_token_is_unavailable_and_sends_nothing() {
    let fixture = configured("http://registry.example.test/team/", KEY);
    assert_unavailable(&fixture, Reason::InsecureRegistryWithToken);
}

#[test]
fn redirect_to_another_host_drops_authorization() {
    let destination = "https://other.example.test/team/pkg";
    let fake = send(
        REGISTRY,
        KEY,
        [Step::Reply(redirect(destination)), Step::Reply(packument())],
    );
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_bearer(&seen[0]);
    assert_eq!(seen[1].url, destination);
    assert!(seen[1].header("Authorization").is_none());
}

#[test]
fn redirect_within_the_token_scope_keeps_authorization() {
    let fake = send(
        REGISTRY,
        KEY,
        [
            Step::Reply(redirect("./next")),
            Step::Reply(redirect("../team/revalidated?from=next")),
            Step::Reply(packument()),
        ],
    );
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[1].url, format!("{REGISTRY}next"));
    assert_eq!(seen[2].url, format!("{REGISTRY}revalidated?from=next"));
    seen.iter().for_each(assert_bearer);
}

#[test]
fn redirect_to_http_drops_authorization() {
    let destination = "http://registry.example.test/team/pkg";
    let fake = send(
        REGISTRY,
        KEY,
        [Step::Reply(redirect(destination)), Step::Reply(packument())],
    );
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_bearer(&seen[0]);
    assert_eq!(seen[1].url, destination);
    assert!(seen[1].header("Authorization").is_none());
}

#[test]
fn more_than_five_redirects_fails() {
    let fixture = configured(REGISTRY, KEY);
    let manifest = fixture.dependency("pkg", "^1");
    let (service, fake) = start(
        &fixture,
        (0..6).map(|_| Step::Reply(redirect("/team/again"))),
    );
    fixture.hints_with(&service, &manifest).unwrap();
    assert!(matches!(
        fixture.update(&service).result,
        Err(FetchError::TooManyRedirects)
    ));
    assert_eq!(fake.seen.lock().unwrap().len(), 6);
}

#[test]
fn basic_auth_and_client_cert_scopes_are_unavailable_and_send_nothing() {
    let fixture = Fixture::new();
    for method in ["_auth", "username", "_password", "certfile", "keyfile"] {
        fixture.user_npmrc(&format!("registry={REGISTRY}\n{KEY}:{method}=example"));
        assert_unavailable(&fixture, Reason::UnsupportedAuth);
    }
}

#[test]
fn token_is_redacted_in_debug_output() {
    let fake = send(REGISTRY, KEY, [Step::Reply(packument())]);
    let seen = fake.seen.lock().unwrap();
    assert_bearer(&seen[0]);
    assert!(seen[0].debug.contains("[redacted]"));
    assert!(!seen[0].debug.contains(&test_secret()));
}

#[test]
fn token_never_appears_in_the_cache_directory() {
    fn check(directory: &Path) -> usize {
        let mut files = 0;
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files += check(&path);
            } else {
                assert!(!fs::read_to_string(path).unwrap().contains(&test_secret()));
                files += 1;
            }
        }
        files
    }

    let fixture = configured(REGISTRY, KEY);
    let mut echo = packument();
    echo.headers[0].1 = test_secret();
    let (service, _) = start(&fixture, [Step::Reply(packument()), Step::Reply(echo)]);
    fixture
        .hints_with(&service, &fixture.dependency("pkg", "^1"))
        .unwrap();
    fixture.update(&service).result.unwrap();
    assert_eq!(check(&fixture.options.cache_dir), 1);
    fixture
        .hints_with(&service, &fixture.dependency("other", "^1"))
        .unwrap();
    assert!(matches!(
        fixture.update(&service).result,
        Err(FetchError::InvalidPackument)
    ));
    assert_eq!(check(&fixture.options.cache_dir), 1);
}

#[test]
fn token_never_appears_in_an_error_or_update() {
    let fixture = configured(REGISTRY, KEY);
    let (service, fake) = start(
        &fixture,
        [Step::Fail(TransportError::Io(format!(
            "Server echoed {}",
            test_secret()
        )))],
    );
    fixture
        .hints_with(&service, &fixture.dependency("pkg", "^1"))
        .unwrap();
    let update = fixture.update(&service);
    assert!(!format!("{update:?}").contains(&test_secret()));
    assert!(
        !update
            .result
            .unwrap_err()
            .to_string()
            .contains(&test_secret())
    );
    assert_bearer(&fake.seen.lock().unwrap()[0]);
}

#[test]
fn request_carries_only_the_documented_headers() {
    let fixture = configured(REGISTRY, KEY);
    let manifest = fixture.dependency("@scope/pkg", "^1");
    let (service, fake) = start(
        &fixture,
        [Step::Reply(packument()), Step::Reply(reply(304))],
    );
    fixture.hints_with(&service, &manifest).unwrap();
    fixture.update(&service).result.unwrap();
    fixture.now.fetch_add(3600, Ordering::Relaxed);
    fixture.hints_with(&service, &manifest).unwrap();
    fixture.update(&service).result.unwrap();

    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (index, request) in seen.iter().enumerate() {
        assert_eq!(request.url, format!("{REGISTRY}@scope%2fpkg"));
        assert_eq!(
            request.header("Accept"),
            Some("application/vnd.npm.install-v1+json")
        );
        assert_eq!(request.header("User-Agent"), Some("tempest"));
        assert_eq!(
            request.header("If-None-Match"),
            (index == 1).then_some("revision-1")
        );
        assert_bearer(request);
        assert_eq!(request.headers.len(), 3 + index);
    }
}

#[test]
fn refresh_backoff_after_unauthorized_clears_when_effective_token_changes() {
    let fixture = configured(REGISTRY, KEY);
    let manifest = fixture.dependency("pkg", "^1");
    let (service, fake) = start(
        &fixture,
        [Step::Reply(reply(401)), Step::Reply(packument())],
    );
    let freshness = || {
        fixture
            .hints_with(&service, &manifest)
            .unwrap()
            .remove(0)
            .freshness
    };

    assert_eq!(freshness(), Freshness::Missing);
    assert!(matches!(
        fixture.update(&service).result,
        Err(FetchError::Unavailable(Reason::Unauthorized))
    ));
    let configure = |token: &str, other: &str| {
        fixture.user_npmrc(&format!(
            "registry={REGISTRY}\n{KEY}:_authToken={token}\n//other.example.test/:_authToken={other}"
        ));
    };
    configure(&test_secret(), "other-fixture-credential");
    assert_eq!(freshness(), Freshness::Unavailable(Reason::Unauthorized));
    assert_eq!(fake.seen.lock().unwrap().len(), 1);

    let replacement = format!("{}-rotated", test_secret());
    configure(&replacement, "other-fixture-credential");
    assert_eq!(freshness(), Freshness::Missing);
    fixture.update(&service).result.unwrap();
    assert_eq!(freshness(), Freshness::Fresh);
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1]
            .header("Authorization")
            .is_some_and(|header| header == format!("Bearer {replacement}"))
    );
}

#[test]
fn token_in_expanded_registry_url_is_refused_before_transport() {
    let mut fixture = Fixture::new();
    fixture.options.env = Arc::new(|name| (name == "FIXTURE_AUTH").then(test_secret));
    fixture.user_npmrc(&format!(
        "registry=https://other.example.test/${{FIXTURE_AUTH}}/\n{KEY}:_authToken=${{FIXTURE_AUTH}}"
    ));
    let manifest = fixture.dependency("pkg", "^1");
    let (service, fake) = start(&fixture, [Step::Reply(packument())]);
    fixture.hints_with(&service, &manifest).unwrap();
    assert!(matches!(
        fixture.update(&service).result,
        Err(FetchError::InvalidUrl)
    ));
    assert!(fake.seen.lock().unwrap().is_empty());
    assert_eq!(fs::read_dir(&fixture.options.cache_dir).unwrap().count(), 0);
}

#[test]
fn token_in_request_url_is_redacted_in_debug() {
    let request = tempest_npm::Request {
        url: format!("https://other.example.test/{}/pkg", test_secret()),
        headers: Vec::new(),
    };
    let debug = format!("{request:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains(&test_secret()));
}
