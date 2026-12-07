use std::fs;

use fogbow_http::Environments;

#[test]
fn legacy_config_supplies_shared_environment_until_the_current_file_exists() {
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let legacy = project.path().join(".tempest/http-env.json");
    let current = project.path().join(".fogbow/http-env.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(legacy, r#"{"local":{"host":"old.example.test"}}"#).unwrap();
    let load = || Environments::load(project.path(), support.path()).unwrap();
    assert_eq!(
        load().get("local", "host").unwrap().value,
        "old.example.test"
    );

    fs::create_dir(current.parent().unwrap()).unwrap();
    fs::write(current, r#"{"local":{"host":"new.example.test"}}"#).unwrap();
    assert_eq!(
        load().get("local", "host").unwrap().value,
        "new.example.test"
    );
}
