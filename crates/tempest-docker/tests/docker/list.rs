use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, body},
    env,
};

const CONTAINERS: &str = include_str!("../../../../fixtures/docker/containers.json");
const IMAGES: &str = include_str!("../../../../fixtures/docker/images.json");
const NETWORKS: &str = include_str!("../../../../fixtures/docker/networks.json");
const VOLUMES: &str = include_str!("../../../../fixtures/docker/volumes.json");

fn fixture(endpoint: &'static str, response: &'static str) -> Engine {
    Engine::unix(move |request| {
        assert_eq!(request.method(), Method::GET);
        let payload = match request.uri().path_and_query().unwrap().as_str() {
            "/_ping" => "OK",
            path if path == endpoint => response,
            path => panic!("unexpected request path {path}"),
        };
        Response::new(body(payload))
    })
}

fn connect(engine: &Engine) -> Docker {
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap()
}

#[test]
fn lists_all_containers_including_stopped_ones() {
    let engine = fixture("/v1.47/containers/json?all=1", CONTAINERS);
    let containers = connect(&engine).containers().unwrap();
    assert_eq!(containers.len(), 2);
    assert_eq!(containers[0].ports[0].public_port, Some(8080));
    assert_eq!(containers[0].ports[0].ip.as_deref(), Some("127.0.0.1"));
    assert_eq!(containers[0].image_id, "sha256:1111");
    assert_eq!(containers[1].state, "exited");
    assert!(containers[1].ports.is_empty());
}

#[test]
fn lists_images_with_null_tags_and_labels() {
    let engine = fixture("/v1.47/images/json", IMAGES);
    let images = connect(&engine).images().unwrap();
    assert_eq!(images[0].repo_tags, ["example/web:latest"]);
    assert_eq!(images[0].size, 4871234567);
    assert!(images[1].repo_tags.is_empty());
    assert!(images[1].repo_digests.is_empty());
    assert!(images[1].labels.is_empty());
}

#[test]
fn lists_networks() {
    let engine = fixture("/v1.47/networks", NETWORKS);
    let networks = connect(&engine).networks().unwrap();
    assert_eq!(networks[0].name, "private");
    assert_eq!(networks[0].driver, "bridge");
    assert_eq!(networks[0].scope, "local");
    assert!(networks[0].internal);
}

#[test]
fn lists_volumes_and_tolerates_a_null_list() {
    let engine = fixture("/v1.47/volumes", VOLUMES);
    let volumes = connect(&engine).volumes().unwrap();
    assert_eq!(volumes[0].name, "example-data");
    assert_eq!(
        volumes[0].mountpoint,
        "/var/lib/docker/volumes/example-data/_data"
    );
    let empty = fixture("/v1.47/volumes", r#"{"Volumes":null,"Warnings":null}"#);
    assert!(connect(&empty).volumes().unwrap().is_empty());
}

#[test]
fn tolerates_unknown_and_missing_fields() {
    let engine = fixture(
        "/v1.47/containers/json?all=1",
        r#"[{"Id":"one","Image":"demo","Created":1,"NewThing":42}]"#,
    );
    let item = connect(&engine).containers().unwrap().remove(0);
    assert_eq!(item.id, "one");
    assert!(item.labels.is_empty());
    assert!(item.ports.is_empty());
}

#[test]
fn maps_a_daemon_error_body_to_its_message() {
    let engine = Engine::unix(|request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        "/v1.47/images/json" => Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(body(r#"{"message":"image store unavailable"}"#))
            .unwrap(),
        path => panic!("unexpected request path {path}"),
    });
    assert!(
        matches!(connect(&engine).images(), Err(DockerError::Api { status: 500, message }) if message == "image store unavailable")
    );
}

#[test]
fn refuses_a_malformed_listing() {
    let incomplete = fixture("/v1.47/networks", r#"[{"Name":"no id"}]"#);
    assert!(matches!(
        connect(&incomplete).networks(),
        Err(DockerError::Decode(_))
    ));
    let oversized = Engine::unix(|request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        "/v1.47/networks" => Response::new(body(vec![b' '; 16 * 1024 * 1024 + 1])),
        path => panic!("unexpected request path {path}"),
    });
    assert!(
        matches!(connect(&oversized).networks(), Err(DockerError::Decode(message)) if message.contains("limit"))
    );
}
