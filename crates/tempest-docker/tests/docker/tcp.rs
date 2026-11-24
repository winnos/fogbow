use std::fs;
use std::io;

use hyper::Response;
use tempest_docker::{Docker, DockerError, Endpoint, TlsFiles};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, body, mutual_tls},
    env,
};

fn connect(engine: &Engine, files: Option<TlsFiles>) -> Result<Docker, DockerError> {
    let Endpoint::Tcp { host, port, .. } = engine.endpoint() else {
        unreachable!()
    };
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    Docker::connect(
        &Endpoint::Tcp {
            host,
            port,
            tls: files,
        },
        &env(project.path(), &trust),
    )
}

#[test]
fn connects_over_plain_tcp() {
    let engine = Engine::tcp(None, |_| Response::new(body("OK")));
    let _docker = connect(&engine, None).unwrap();
    assert_eq!(engine.requests()[0].path, "/_ping");
}

#[test]
fn connects_and_lists_with_mutual_tls_from_pem_files() {
    let dir = tempfile::tempdir().unwrap();
    let (server, files) = mutual_tls(dir.path());
    let engine = Engine::tcp(Some(server), |request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        "/v1.47/containers/json" => Response::new(body(include_str!(
            "../../../../fixtures/docker/containers.json"
        ))),
        path => panic!("unexpected request path {path}"),
    });
    let docker = connect(&engine, Some(files)).unwrap();
    assert_eq!(docker.containers().unwrap()[0].names, ["/example-web"]);
}

#[test]
fn refuses_a_server_signed_by_another_ca() {
    let dir = tempfile::tempdir().unwrap();
    let (server, mut correct) = mutual_tls(&dir.path().join("correct"));
    let (_, wrong) = mutual_tls(&dir.path().join("wrong"));
    correct.ca = wrong.ca;
    let engine = Engine::tcp(Some(server), |_| Response::new(body("OK")));
    assert!(matches!(
        connect(&engine, Some(correct)),
        Err(DockerError::Connect(_))
    ));
    assert!(engine.requests().is_empty());
}

#[test]
fn is_refused_when_the_client_certificate_is_from_another_ca() {
    let dir = tempfile::tempdir().unwrap();
    let (server, mut correct) = mutual_tls(&dir.path().join("correct"));
    let (_, wrong) = mutual_tls(&dir.path().join("wrong"));
    correct.cert = wrong.cert;
    correct.key = wrong.key;
    let engine = Engine::tcp(Some(server), |_| Response::new(body("OK")));
    assert!(matches!(
        connect(&engine, Some(correct)),
        Err(DockerError::Connect(_))
    ));
    assert!(engine.requests().is_empty());
}

#[test]
fn reports_unreadable_or_malformed_pem_files() {
    let dir = tempfile::tempdir().unwrap();
    let (server, files) = mutual_tls(dir.path());
    let engine = Engine::tcp(Some(server), |_| Response::new(body("OK")));
    fs::remove_file(&files.key).unwrap();
    assert!(
        matches!(connect(&engine, Some(files.clone())), Err(DockerError::Connect(error)) if error.kind() == io::ErrorKind::InvalidData)
    );
    fs::write(&files.key, "malformed PEM").unwrap();
    let error = connect(&engine, Some(files)).err().unwrap();
    assert!(
        matches!(&error, DockerError::Connect(error) if error.kind() == io::ErrorKind::InvalidData)
    );
    assert!(!format!("{error:?}").contains("malformed PEM"));
    assert!(engine.requests().is_empty());
}
