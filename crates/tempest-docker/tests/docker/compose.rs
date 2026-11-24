use hyper::{Method, Response};
use tempest_docker::{Container, Docker, compose_projects};
use tempest_project::TrustStore;

use crate::support::{
    engine::{Engine, body},
    env,
};

const CONTAINERS: &str = include_str!("../../../../fixtures/docker/containers-compose.json");

fn containers() -> Vec<Container> {
    serde_json::from_str(CONTAINERS).unwrap()
}

#[test]
fn groups_containers_by_compose_project_label() {
    let projects = compose_projects(&containers());
    assert_eq!(
        projects
            .iter()
            .map(|project| project.name.as_str())
            .collect::<Vec<_>>(),
        ["jobs", "shop"]
    );
    assert_eq!(
        projects[1]
            .containers
            .iter()
            .map(|container| container.id.as_str())
            .collect::<Vec<_>>(),
        ["shop-web", "shop-db"]
    );
    assert_eq!(projects[1].working_dir.as_deref(), Some("/example/shop"));
}

#[test]
fn keeps_projects_whose_containers_are_all_stopped() {
    let projects = compose_projects(&containers());
    assert_eq!(projects[0].name, "jobs");
    assert_eq!(projects[0].containers[0].state, "exited");
}

#[test]
fn splits_config_files_on_commas() {
    let projects = compose_projects(&containers());
    assert_eq!(
        projects[1].config_files,
        [
            "/example/shop/compose.yaml",
            "/example/shop/compose.local.yaml"
        ]
    );
}

#[test]
fn ignores_containers_without_the_label() {
    let containers = containers();
    assert_eq!(containers.last().unwrap().id, "standalone");
    assert!(compose_projects(&containers[3..]).is_empty());
}

#[test]
fn lists_compose_projects_from_the_daemon() {
    let engine = Engine::unix(|request| {
        assert_eq!(request.method(), Method::GET);
        match request.uri().path_and_query().unwrap().as_str() {
            "/_ping" => Response::new(body("OK")),
            "/v1.47/containers/json?all=1" => Response::new(body(CONTAINERS)),
            path => panic!("unexpected request path {path}"),
        }
    });
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap();
    assert_eq!(
        docker.compose_projects().unwrap(),
        compose_projects(&containers())
    );
    assert_eq!(engine.requests().len(), 2);
}
