use std::fs;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE};
use hyper::{Method, Response, StatusCode};
use serde_json::{Value, json};
use tempest_docker::{Docker, DockerError, Progress, ProgressEvent};

use crate::support::{
    cli::{Cli, quote, quoted},
    engine::{Engine, TestBody, body},
};

const PROGRESS: &str = include_str!("../../../../fixtures/docker/push-progress.jsonl");
const AUTHS: &str = include_str!("../../../../fixtures/docker/config-auths.json");
const HELPERS: &str = include_str!("../../../../fixtures/docker/config-helper.json");
const REGISTRY: &str = "registry.example.invalid:5000";
const HUB_KEY: &str = "https://index.docker.io/v1/";
const PUSH: &str = "/v1.47/images/registry.example.invalid%3A5000%2Fdemo/push?tag=v2";
const IMAGE: &str = "registry.example.invalid:5000/demo:v2";
const WAIT: Duration = Duration::from_secs(2);

fn daemon(
    path: &'static str,
    response: impl Fn(Value) -> Response<TestBody> + Send + Sync + 'static,
) -> Engine {
    Engine::unix(
        move |request| match request.uri().path_and_query().unwrap().as_str() {
            "/_ping" => Response::new(body("OK")),
            actual if actual == path => {
                assert_eq!(request.method(), Method::POST);
                let header = request.headers().get("x-registry-auth").unwrap();
                let decoded = URL_SAFE.decode(header.as_bytes()).unwrap();
                response(serde_json::from_slice(&decoded).unwrap())
            }
            actual => panic!("unexpected request path {actual}"),
        },
    )
}

fn config(cli: &Cli, contents: &str) {
    fs::write(cli.env().config_dir.join("config.json"), contents).unwrap();
}

fn helper(cli: &Cli) {
    let script = format!(
        "IFS= read -r server\nprintf '%s' \"$server\" > {}\nprintf '%s' {}",
        quote(&cli.path().join("helper-server")),
        quoted(r#"{"Username":"fixture-helper","Secret":"fixture-helper-value"}"#)
    );
    cli.install("docker-credential-fake", &script);
}

fn next(progress: &Progress) -> ProgressEvent {
    progress.events().recv_timeout(WAIT).unwrap()
}

fn finished(progress: Progress) {
    loop {
        match next(&progress) {
            ProgressEvent::Status { .. } => continue,
            ProgressEvent::Finished => break,
            event => panic!("unexpected event {event:?}"),
        }
    }
    assert_eq!(
        progress.events().recv_timeout(WAIT).unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
}

#[test]
fn pushes_with_credentials_from_config_auths() {
    let cli = Cli::new(false);
    config(&cli, AUTHS);
    let engine = daemon(PUSH, |auth| {
        assert_eq!(
            auth,
            json!({"username":"user","password":"pass","serveraddress":REGISTRY})
        );
        Response::new(body(PROGRESS))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    let progress = docker.push(IMAGE).unwrap();
    assert!(
        matches!(next(&progress), ProgressEvent::Status { id: Some(id), current: Some(200), total: Some(500), .. } if id == "layer2")
    );
    assert!(matches!(next(&progress), ProgressEvent::Status { status, .. } if status == "Pushed"));
    assert!(matches!(next(&progress), ProgressEvent::Finished));
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn pushes_with_credentials_from_a_credential_helper() {
    let cli = Cli::new(true);
    config(&cli, r#"{"credsStore":"fake"}"#);
    helper(&cli);
    let engine = daemon(PUSH, |auth| {
        assert_eq!(
            auth,
            json!({"username":"fixture-helper","password":"fixture-helper-value","serveraddress":REGISTRY})
        );
        Response::new(body(PROGRESS))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    cli.children.expect_spawns(1);
    finished(docker.push(IMAGE).unwrap());
    let [pid] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(pid), ["get"]);
    assert_eq!(
        fs::read_to_string(cli.path().join("helper-server")).unwrap(),
        REGISTRY
    );
    cli.children.assert_gone();
}

#[test]
fn prefers_a_registry_specific_helper_over_the_store() {
    let cli = Cli::new(true);
    config(&cli, HELPERS);
    helper(&cli);
    cli.install("docker-credential-unused", "exit 99");
    let engine = daemon(PUSH, |auth| {
        assert_eq!(auth["username"], "fixture-helper");
        Response::new(body(""))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    cli.children.expect_spawns(1);
    assert!(matches!(
        next(&docker.push(IMAGE).unwrap()),
        ProgressEvent::Finished
    ));
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn sends_an_empty_auth_object_without_credentials() {
    let cli = Cli::new(false);
    let engine = daemon(PUSH, |auth| {
        assert_eq!(auth, json!({}));
        Response::new(body(""))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    assert!(matches!(
        next(&docker.push(IMAGE).unwrap()),
        ProgressEvent::Finished
    ));
    cli.children.assert_gone();
}

#[test]
fn refuses_to_run_a_helper_for_an_untrusted_root() {
    let cli = Cli::new(false);
    config(&cli, HELPERS);
    helper(&cli);
    let engine = daemon(PUSH, |_| panic!("push should be refused before sending"));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    assert!(matches!(docker.push(IMAGE), Err(DockerError::Untrusted)));
    assert!(cli.children.pids().is_empty());
    assert_eq!(engine.requests().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn reports_a_failing_helper() {
    let cli = Cli::new(true);
    config(&cli, HELPERS);
    cli.install(
        "docker-credential-fake",
        "printf 'synthetic-secrecy-fixture' >&2\nexit 27",
    );
    let engine = daemon(PUSH, |_| panic!("push should be refused before sending"));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    cli.children.expect_spawns(1);
    let error = docker.push(IMAGE).err().unwrap();
    assert!(
        matches!(&error, DockerError::Cli { code: Some(27), stderr } if stderr == "Docker credential helper failed")
    );
    assert!(!format!("{error:?} {error}").contains("synthetic-secrecy-fixture"));
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn reports_an_error_line_mid_push() {
    let cli = Cli::new(false);
    let engine = daemon(PUSH, |_| {
        Response::new(body(
            "{\"status\":\"Pushing\"}\n{\"error\":\"registry denied push\"}\n",
        ))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    let progress = docker.push(IMAGE).unwrap();
    assert!(matches!(next(&progress), ProgressEvent::Status { .. }));
    assert!(
        matches!(next(&progress), ProgressEvent::Failed(DockerError::ImageProgress(message)) if message == "registry denied push")
    );
    assert_eq!(
        progress.events().recv_timeout(WAIT).unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
    cli.children.assert_gone();
}

#[test]
fn keeps_the_secret_out_of_errors() {
    let cli = Cli::new(false);
    config(&cli, AUTHS);
    let refused = daemon(PUSH, |auth| {
        let password = auth["password"].as_str().unwrap();
        Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(body(
                json!({"message": format!("bad credential {password}")}).to_string(),
            ))
            .unwrap()
    });
    let docker = Docker::connect(&refused.endpoint(), &cli.env()).unwrap();
    let error = docker.push(IMAGE).err().unwrap();
    assert!(
        matches!(&error, DockerError::Api { status: 401, message } if message == "Docker daemon rejected authenticated push")
    );
    assert!(!format!("{error:?} {error}").contains("pass"));

    let streaming = daemon(PUSH, |auth| {
        Response::new(body(format!(
            "{}\n{}\n",
            json!({"status":auth["password"]}),
            json!({"error":auth["password"]})
        )))
    });
    let docker = Docker::connect(&streaming.endpoint(), &cli.env()).unwrap();
    let progress = docker.push(IMAGE).unwrap();
    assert!(
        matches!(next(&progress), ProgressEvent::Status { status, .. } if status == "[redacted]")
    );
    assert!(
        matches!(next(&progress), ProgressEvent::Failed(DockerError::ImageProgress(message)) if message == "authenticated push failed")
    );
    cli.children.assert_gone();
}

#[test]
fn pushes_to_docker_hub_with_the_index_server_key() {
    let cli = Cli::new(true);
    config(&cli, AUTHS);
    let engine = daemon("/v1.47/images/example%2Fweb/push?tag=latest", |auth| {
        assert_eq!(auth["serveraddress"], HUB_KEY);
        assert_eq!(auth["username"], "user");
        Response::new(body(""))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    assert!(matches!(
        next(&docker.push("example/web").unwrap()),
        ProgressEvent::Finished
    ));
    config(
        &cli,
        r#"{"credHelpers":{"https://index.docker.io/v1/":"fake"}}"#,
    );
    helper(&cli);
    cli.children.expect_spawns(1);
    let engine = daemon(
        "/v1.47/images/docker.io%2Fexample%2Fweb/push?tag=latest",
        |auth| {
            assert_eq!(auth["serveraddress"], HUB_KEY);
            assert_eq!(auth["username"], "fixture-helper");
            Response::new(body(""))
        },
    );
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    assert!(matches!(
        next(&docker.push("docker.io/example/web").unwrap()),
        ProgressEvent::Finished
    ));
    assert_eq!(
        fs::read_to_string(cli.path().join("helper-server")).unwrap(),
        HUB_KEY
    );
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn keeps_the_secret_out_of_a_malformed_progress_line() {
    let cli = Cli::new(false);
    config(&cli, AUTHS);
    let engine = daemon(PUSH, |auth| {
        // serde reports the offending string in an invalid-type error.
        Response::new(body(format!(
            "{}\n",
            json!({"status": "Pushing", "progressDetail": {"current": auth["password"]}})
        )))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    let progress = docker.push(IMAGE).unwrap();
    let event = next(&progress);
    assert!(
        matches!(&event, ProgressEvent::Failed(DockerError::Decode(message)) if message == "invalid authenticated push response"),
        "{event:?}"
    );
    assert!(!format!("{event:?}").contains("pass"));
    cli.children.assert_gone();
}

#[test]
fn keeps_helper_output_out_of_a_malformed_helper_response() {
    let cli = Cli::new(true);
    config(&cli, HELPERS);
    cli.install(
        "docker-credential-fake",
        "printf '%s' '{\"Username\":\"u\",\"Secret\":\"synthetic-secrecy-fixture\"'",
    );
    let engine = daemon(PUSH, |_| panic!("push should be refused before sending"));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    cli.children.expect_spawns(1);
    let error = docker.push(IMAGE).err().unwrap();
    assert!(
        matches!(&error, DockerError::Decode(message) if message == "invalid Docker credential helper response")
    );
    assert!(!format!("{error:?} {error}").contains("synthetic-secrecy-fixture"));
    assert_eq!(engine.requests().len(), 1);
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn keeps_a_malformed_auths_entry_out_of_errors() {
    let cli = Cli::new(false);
    for auths in [
        r#"{"auths":{"registry.example.invalid:5000":{"auth":"not base64 synthetic-secrecy-fixture"}}}"#,
        // "synthetic-secrecy-fixture" without a colon separator, base64-encoded.
        r#"{"auths":{"registry.example.invalid:5000":{"auth":"c3ludGhldGljLXNlY3JlY3ktZml4dHVyZQ=="}}}"#,
        r#"{"auths":{"registry.example.invalid:5000":{"auth":"synthetic-secrecy-fixture"}"#,
    ] {
        config(&cli, auths);
        let engine = daemon(PUSH, |_| panic!("push should be refused before sending"));
        let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
        let error = docker.push(IMAGE).err().unwrap();
        assert!(matches!(&error, DockerError::Decode(_)), "{auths}");
        let text = format!("{error:?} {error}");
        assert!(!text.contains("synthetic-secrecy-fixture"), "{text}");
        assert!(!text.contains("c3ludGhl"), "{text}");
        assert_eq!(engine.requests().len(), 1);
    }
    cli.children.assert_gone();
}

#[test]
fn pushes_with_legacy_registry_urls_in_auths() {
    for (image, path, registry, key) in [
        (
            IMAGE,
            PUSH,
            REGISTRY,
            "https://registry.example.invalid:5000/token",
        ),
        (
            "alpine",
            "/v1.47/images/alpine/push?tag=latest",
            HUB_KEY,
            "index.docker.io",
        ),
        (
            "alpine",
            "/v1.47/images/alpine/push?tag=latest",
            HUB_KEY,
            "http://index.docker.io/v1/",
        ),
    ] {
        let cli = Cli::new(false);
        config(
            &cli,
            &json!({"auths": {key: {"auth": "dXNlcjpwYXNz"}}}).to_string(),
        );
        let engine = daemon(path, move |auth| {
            assert_eq!(
                auth,
                json!({"username": "user", "password": "pass", "serveraddress": registry})
            );
            Response::new(body(PROGRESS))
        });
        let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();

        finished(docker.push(image).unwrap());
    }
}
