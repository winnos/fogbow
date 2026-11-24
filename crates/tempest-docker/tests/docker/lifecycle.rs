use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError, RemoveOptions};
use tempest_project::TrustStore;
use tokio::sync::oneshot;

use crate::support::{
    engine::{Engine, body, body_after},
    env,
};

fn fixture(status: StatusCode, payload: &'static str) -> (Engine, Docker) {
    let engine = Engine::unix(move |request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        path if path.ends_with("/json") => Response::new(body(r#"{"Config":{}}"#)),
        _ => Response::builder()
            .status(status)
            .body(body(payload))
            .unwrap(),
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
            (&Method::GET, "/v1.47/containers/web.a-1/json"),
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

#[test]
fn stop_uses_the_inspected_timeout_without_sending_a_grace_override() {
    let engine = Engine::unix(|request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        "/v1.47/containers/web/json" => Response::new(body(r#"{"Config":{"StopTimeout":30}}"#)),
        "/v1.47/containers/web/stop" if request.uri().query().is_none() => {
            Response::new(body_after(tokio::time::sleep(Duration::from_secs(11))))
        }
        path => panic!("unexpected Engine request: {path}"),
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();

    docker.stop("web", None).unwrap();
}

#[test]
fn lists_containers_while_a_long_stop_is_in_flight() {
    let (stopping, stop_started) = mpsc::channel();
    let (finish, stopped) = oneshot::channel();
    let stopped = Mutex::new(Some(stopped));
    let engine = Engine::unix(move |request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        "/v1.47/containers/web/stop" => {
            assert_eq!(request.uri().query(), Some("t=30"));
            let stopped = stopped.lock().unwrap().take().unwrap();
            stopping.send(()).unwrap();
            Response::new(body_after(async {
                let _ = tokio::time::timeout(Duration::from_secs(12), stopped).await;
            }))
        }
        "/v1.47/containers/json" => Response::new(body("[]")),
        path => panic!("unexpected Engine request: {path}"),
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();

    thread::scope(|scope| {
        let stop = scope.spawn(|| docker.stop("web", Some(30)));
        stop_started.recv_timeout(Duration::from_secs(5)).unwrap();
        let listed = docker.containers();
        let connections = engine.active_connections();
        let _ = finish.send(());
        stop.join().unwrap().unwrap();
        assert!(listed.unwrap().is_empty());
        assert_eq!(connections, 2);
    });
}
