use std::io;

use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError, Endpoint};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, body},
    env,
};

#[test]
fn connects_over_a_unix_socket_and_pings() {
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let _docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();
    let requests = engine.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, Method::GET);
    assert_eq!(requests[0].path, "/_ping");
    assert_eq!(requests[0].host.as_deref(), Some("api.moby.localhost"));
}

#[test]
fn reports_a_missing_socket_as_a_connect_error() {
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let endpoint = Endpoint::Unix(project.path().join("missing"));
    let result = Docker::connect(&endpoint, &env(project.path(), &trust));
    assert!(
        matches!(result, Err(DockerError::Connect(error)) if error.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn reports_a_failed_ping_as_an_api_error() {
    let engine = Engine::unix(|_| {
        Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(body("offline"))
            .unwrap()
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let result = Docker::connect(&engine.endpoint(), &env(project.path(), &trust));
    assert!(
        matches!(result, Err(DockerError::Api { status: 503, message }) if message == "offline")
    );
}

#[test]
fn connects_for_an_untrusted_root_without_spawning() {
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    assert!(!trust.is_trusted(project.path()));
    assert!(Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).is_ok());
}

#[test]
fn dropping_the_client_releases_its_connection() {
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();
    assert_eq!(engine.active_connections(), 1);
    drop(docker);
    engine.wait_for_idle();
}

#[test]
fn refuses_a_daemon_below_the_supported_minimum() {
    let engine = Engine::unix_versioned("1.40", (1, 24), |_| Response::new(body("OK")));
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let result = Docker::connect(&engine.endpoint(), &env(project.path(), &trust));
    assert!(matches!(
        result,
        Err(DockerError::UnsupportedApiVersion {
            major: 1,
            minor: 40
        })
    ));
    assert_eq!(engine.requests().len(), 1);
}
