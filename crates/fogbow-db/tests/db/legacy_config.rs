use std::fs;

use fogbow_db::{EngineKind, Sources};

use crate::support::{Project, source};

#[test]
fn legacy_config_sources_are_preserved_when_saving_to_the_current_path() {
    let project = Project::new();
    let root = project.root.path();
    let legacy = root.join(".tempest/data-sources.json");
    let current = root.join(".fogbow/data-sources.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    let original =
        r#"{"legacy":{"name":"Legacy database","engine":"sqlite","path":"sample.sqlite"}}"#;
    fs::write(&legacy, original).unwrap();
    let sources = Sources::new(root);
    assert_eq!(sources.load().unwrap()["legacy"].name, "Legacy database");

    sources
        .save(
            project.app_support.path(),
            "new",
            &source(EngineKind::Sqlite),
        )
        .unwrap();
    assert!(current.is_file());
    assert_eq!(fs::read_to_string(legacy).unwrap(), original);
    assert_eq!(
        sources
            .load()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["legacy", "new"]
    );
}
