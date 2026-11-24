use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError, RemoveOptions};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, body},
    env,
};

fn fixture(status: StatusCode, payload: &'static str) -> (Engine, Docker) {
    let engine = Engine::unix(move |request| {
        if request.uri().path() == "/_ping" {
            Response::new(body("OK"))
        } else {
            Response::builder()
                .status(status)
                .body(body(payload))
                .unwrap()
        }
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();
    (engine, docker)
}

#[test]
fn starts_stops_restarts_and_removes_a_container() {
    let (engine, docker) = fixture(StatusCode::NO_CONTENT, "");
    docker.start("web.a-1").unwrap();
    docker.stop("web.a-1", Some(20)).unwrap();
    docker.restart("web.a-1", None).unwrap();
    docker
        .remove(
            "web.a-1",
            RemoveOptions {
                force: true,
                volumes: false,
            },
        )
        .unwrap();
    let requests = engine.requests();
    let ops: Vec<_> = requests[1..]
        .iter()
        .map(|request| (&request.method, request.path.as_str()))
        .collect();
    assert_eq!(
        ops,
        [
            (&Method::POST, "/v1.47/containers/web.a-1/start"),
            (&Method::POST, "/v1.47/containers/web.a-1/stop?t=20"),
            (&Method::POST, "/v1.47/containers/web.a-1/restart"),
            (
                &Method::DELETE,
                "/v1.47/containers/web.a-1?force=true&v=false"
            ),
        ]
    );
}

#[test]
fn reports_304_as_already_in_state() {
    let (_engine, docker) = fixture(StatusCode::NOT_MODIFIED, "");
    assert!(matches!(
        docker.stop("web", None),
        Err(DockerError::AlreadyInState)
    ));
}

#[test]
fn reports_404_as_not_found() {
    let (_engine, docker) = fixture(
        StatusCode::NOT_FOUND,
        r#"{"message":"No such container: web"}"#,
    );
    assert!(
        matches!(docker.start("web"), Err(DockerError::NotFound(message)) if message == "No such container: web")
    );
}

#[test]
fn reports_409_as_conflict_with_the_daemon_message() {
    let (_engine, docker) = fixture(
        StatusCode::CONFLICT,
        r#"{"message":"container is running"}"#,
    );
    assert!(
        matches!(docker.remove("web", RemoveOptions::default()), Err(DockerError::Conflict(message)) if message == "container is running")
    );
}

#[test]
fn refuses_a_container_reference_with_a_slash_or_leading_dash() {
    let (engine, docker) = fixture(StatusCode::NO_CONTENT, "");
    for reference in ["web/exec", "-web", "web%2Fexec", "", ".."] {
        assert!(
            matches!(docker.start(reference), Err(DockerError::Invalid(_))),
            "{reference}"
        );
    }
    assert_eq!(engine.requests().len(), 1);
    assert_eq!(engine.requests()[0].path, "/_ping");
}
