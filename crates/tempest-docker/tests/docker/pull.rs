use std::io;
use std::time::Duration;

use bytes::Bytes;
use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError, Progress, ProgressEvent};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, TestBody, body, chunks},
    env,
};

const PROGRESS: &str = include_str!("../../../../fixtures/docker/pull-progress.jsonl");
const ERROR: &str = include_str!("../../../../fixtures/docker/pull-error.jsonl");
const BASE: &str = "/v1.47/images/create?";
const WAIT: Duration = Duration::from_secs(2);

fn daemon(
    path: String,
    response: impl Fn() -> Response<TestBody> + Send + Sync + 'static,
) -> (Engine, Docker) {
    let engine =
        Engine::unix(
            move |request| match request.uri().path_and_query().unwrap().as_str() {
                "/_ping" => Response::new(body("OK")),
                actual if actual == path => {
                    assert_eq!(request.method(), Method::POST);
                    response()
                }
                actual => panic!("unexpected request path {actual}; expected {path}"),
            },
        );
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();
    (engine, docker)
}

fn next(progress: &Progress) -> ProgressEvent {
    progress.events().recv_timeout(WAIT).unwrap()
}

#[test]
fn pulls_with_byte_progress() {
    let (_engine, docker) = daemon(format!("{BASE}fromImage=example%2Fweb&tag=Edge"), || {
        let (first, rest) = PROGRESS.as_bytes().split_at(23);
        let (second, third) = rest.split_at(30);
        Response::new(chunks(
            [first, second, third].map(Bytes::from_static),
            false,
        ))
    });
    let progress = docker.pull("example/web:Edge").unwrap();
    assert!(
        matches!(next(&progress), ProgressEvent::Status { id: Some(id), current: Some(128), total: Some(512), .. } if id == "layer1")
    );
    assert!(
        matches!(next(&progress), ProgressEvent::Status { status, .. } if status == "Pull complete")
    );
    assert!(matches!(next(&progress), ProgressEvent::Finished));
}

#[test]
fn defaults_to_the_latest_tag() {
    let (_engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), || {
        Response::new(body(""))
    });
    assert!(matches!(
        next(&docker.pull("alpine").unwrap()),
        ProgressEvent::Finished
    ));
}

#[test]
fn keeps_a_registry_port_out_of_the_tag() {
    let (_engine, docker) = daemon(
        format!("{BASE}fromImage=registry.example.invalid%3A5000%2Fteam%2Fimage&tag=v2"),
        || Response::new(body("")),
    );
    assert!(matches!(
        next(
            &docker
                .pull("registry.example.invalid:5000/team/image:v2")
                .unwrap()
        ),
        ProgressEvent::Finished
    ));
}

#[test]
fn sends_no_tag_for_a_digest_reference() {
    let digest = "a".repeat(64);
    let (_engine, docker) = daemon(
        format!("{BASE}fromImage=example%2Fimage%40sha256%3A{digest}"),
        || Response::new(body("")),
    );
    assert!(matches!(
        next(
            &docker
                .pull(&format!("example/image@sha256:{digest}"))
                .unwrap()
        ),
        ProgressEvent::Finished
    ));
}

#[test]
fn reports_an_error_line_mid_pull() {
    let (_engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), || {
        Response::new(body(ERROR))
    });
    let progress = docker.pull("alpine").unwrap();
    assert!(matches!(next(&progress), ProgressEvent::Status { .. }));
    assert!(
        matches!(next(&progress), ProgressEvent::Failed(DockerError::ImageProgress(message)) if message == "registry closed the connection")
    );
    assert_eq!(
        progress.events().recv_timeout(WAIT).unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
}

#[test]
fn reports_a_refused_pull() {
    let (_engine, docker) = daemon(format!("{BASE}fromImage=missing&tag=latest"), || {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(body(r#"{"message":"manifest unknown"}"#))
            .unwrap()
    });
    assert!(
        matches!(docker.pull("missing"), Err(DockerError::Api { status: 404, message }) if message == "manifest unknown")
    );
}

#[test]
fn refuses_an_image_reference_with_spaces_or_a_leading_dash() {
    let (engine, docker) = daemon(String::new(), || unreachable!());
    for image in [
        "bad image",
        "-bad",
        "foo/../bar",
        "foo/./bar",
        "foo//bar",
        "example/Bad",
        "foo/a___b",
        "foo/bar%2Fbaz",
        "repo@invalid",
        "repo:",
        "example.invalid:aa/repo",
    ] {
        assert!(
            matches!(docker.pull(image), Err(DockerError::Invalid(_))),
            "{image}"
        );
    }
    assert_eq!(engine.requests().len(), 1);
}

#[test]
fn dropping_the_client_ends_open_progress() {
    let (engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), || {
        Response::new(chunks([], true))
    });
    let progress = docker.pull("alpine").unwrap();
    assert_eq!(engine.active_connections(), 2);
    drop(docker);
    assert!(
        matches!(next(&progress), ProgressEvent::Failed(DockerError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe)
    );
    engine.wait_for_idle();
}

fn until_terminal(progress: &Progress) -> ProgressEvent {
    loop {
        match next(progress) {
            ProgressEvent::Status { .. } => continue,
            event => return event,
        }
    }
}

#[test]
fn reports_a_malformed_progress_line() {
    for line in [
        "{\"status\":\"Pulling\"}\nnot json\n",
        "{\"status\":\"Pulling\"}\n{\"status\":\"Download\"",
        "{\"progressDetail\":{\"current\":-1},\"status\":\"x\"}\n",
    ] {
        let (_engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), move || {
            Response::new(body(line))
        });
        let progress = docker.pull("alpine").unwrap();
        assert!(
            matches!(
                until_terminal(&progress),
                ProgressEvent::Failed(DockerError::Decode(_))
            ),
            "{line:?}"
        );
        assert_eq!(
            progress.events().recv_timeout(WAIT).unwrap_err(),
            std::sync::mpsc::RecvTimeoutError::Disconnected
        );
    }
}

#[test]
fn refuses_a_progress_line_over_one_mib_without_a_newline() {
    let (engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), || {
        let line = format!("{{\"status\":\"{}", "x".repeat(1024 * 1024));
        Response::new(chunks([Bytes::from(line)], true))
    });
    let progress = docker.pull("alpine").unwrap();
    assert!(matches!(
        until_terminal(&progress),
        ProgressEvent::Failed(DockerError::Decode(message)) if message.contains("1 MiB")
    ));
    engine.wait_for_connections(1);
}

#[test]
fn ignores_blank_lines_and_status_free_rows() {
    let (_engine, docker) = daemon(format!("{BASE}fromImage=alpine&tag=latest"), || {
        Response::new(body(
            "\n\r\n   \n{\"id\":\"layer\"}\n{\"status\":\"Done\"}\n\n",
        ))
    });
    let progress = docker.pull("alpine").unwrap();
    assert!(matches!(next(&progress), ProgressEvent::Status { status, .. } if status == "Done"));
    assert!(matches!(next(&progress), ProgressEvent::Finished));
}

#[test]
fn pulls_a_private_image_with_registry_credentials() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE};
    use serde_json::{Value, json};

    let (seen, header) = std::sync::mpsc::sync_channel(1);
    let engine = Engine::unix(move |request| {
        if request.uri().path() == "/_ping" {
            return Response::new(body("OK"));
        }
        assert_eq!(
            request.uri().path_and_query().unwrap().as_str(),
            "/v1.47/images/create?fromImage=registry.example.invalid%3A5000%2Fdemo&tag=v2"
        );
        let auth: Option<Value> = request.headers().get("x-registry-auth").map(|header| {
            serde_json::from_slice(&URL_SAFE.decode(header.as_bytes()).unwrap()).unwrap()
        });
        seen.send(auth).unwrap();
        Response::new(body(PROGRESS))
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    std::fs::write(
        project.path().join("config.json"),
        include_str!("../../../../fixtures/docker/config-auths.json"),
    )
    .unwrap();
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();

    let progress = docker
        .pull("registry.example.invalid:5000/demo:v2")
        .unwrap();
    assert_eq!(
        header.recv_timeout(WAIT).unwrap(),
        Some(
            json!({"username":"user","password":"pass","serveraddress":"registry.example.invalid:5000"})
        )
    );
    assert!(matches!(until_terminal(&progress), ProgressEvent::Finished));
}

#[test]
fn rejects_pull_credentials_over_plain_remote_tcp() {
    use tempest_docker::Endpoint;

    let engine = Engine::tcp(None, |_| Response::new(body("OK")));
    let Endpoint::Tcp { port, .. } = engine.endpoint() else {
        unreachable!()
    };
    // The unspecified address reaches the loopback fixture without DNS but is refused for auth.
    let endpoint = Endpoint::parse(&format!("tcp://0.0.0.0:{port}")).unwrap();
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    std::fs::write(
        project.path().join("config.json"),
        include_str!("../../../../fixtures/docker/config-auths.json"),
    )
    .unwrap();
    let docker = Docker::connect(&endpoint, &env(project.path(), &trust)).unwrap();

    assert!(
        matches!(docker.pull("registry.example.invalid:5000/demo:v2"), Err(DockerError::Invalid(message))
            if message.contains("unencrypted TCP"))
    );
    assert_eq!(engine.requests().len(), 1);
    assert_eq!(engine.requests()[0].path, "/_ping");
}
