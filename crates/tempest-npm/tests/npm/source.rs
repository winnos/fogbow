use std::{path::Path, sync::Arc};

use tempest_npm::{Request, Response, Source, Transport, TransportError};

use super::{DEFAULT_REGISTRY, Fixture};

#[test]
fn tempest_cache_wins_over_cacache() {
    let fixture = Fixture::new();
    let cache = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/npm-hints-sample"
    ));
    fixture.user_npmrc(&format!("cache={}", cache.display()));
    fixture.seed(
        DEFAULT_REGISTRY,
        "react",
        &["21.0.0"],
        &[("latest", "21.0.0")],
    );
    let manifest = fixture.dependency("react", "^18.2.0");
    let hint = fixture
        .source_hints(
            &fixture.service(),
            &manifest,
            r#"{"dependencies":{"react":"^18.2.0"}}"#,
        )
        .remove(0);
    assert_eq!(hint.source, Some(Source::TempestCache));
    assert_eq!(hint.latest.as_deref(), Some("21.0.0"));
}

#[test]
fn hints_for_source_ranges_match_the_unsaved_text() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1.0.0");
    let source = r#"{"name":"other","dependencies": {"new":"~2.3.4"}}"#;
    let hint = fixture
        .source_hints(&fixture.service(), &manifest, source)
        .remove(0);
    assert_eq!(&source[hint.name_range], "new");
    assert_eq!(&source[hint.declared_range], "~2.3.4");
}

#[test]
fn network_off_never_calls_the_transport() {
    struct NoTransport;
    impl Transport for NoTransport {
        fn get(&self, _: &Request) -> Result<Response, TransportError> {
            panic!("offline test attempted a registry request")
        }
    }
    let fixture = Fixture::new();
    let service = fixture.service_with(false, Arc::new(NoTransport));
    let manifest = fixture.dependency("pkg", "^1");
    let hint = fixture
        .source_hints(&service, &manifest, r#"{"dependencies":{"pkg":"^1"}}"#)
        .remove(0);
    assert!(hint.latest.is_none());
    assert!(matches!(
        service.updates().try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}
