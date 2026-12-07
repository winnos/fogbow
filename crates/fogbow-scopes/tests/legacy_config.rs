use std::fs;

use fogbow_scopes::{CONFIG_PATH, ScopeFile, save_scopes};

#[test]
fn legacy_config_is_loaded_and_changes_are_written_to_the_current_file() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(".tempest/scopes.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    let original = r#"{
        // My scope
        "scopes":[{"name":"Legacy","pattern":"src/**"}]
    }"#;
    fs::write(&legacy, original).unwrap();
    let loaded = ScopeFile::load(root).unwrap();
    assert_eq!(loaded.scopes()[0].scope.name, "Legacy");

    let mut scope = loaded.scopes()[0].scope.clone();
    scope.name = "Current".into();
    save_scopes(root, &loaded, &[(Some(0), scope)]).unwrap();
    assert_eq!(fs::read_to_string(legacy).unwrap(), original);
    assert!(
        fs::read_to_string(root.join(CONFIG_PATH))
            .unwrap()
            .contains("// My scope")
    );
    assert_eq!(
        ScopeFile::load(root).unwrap().scopes()[0].scope.name,
        "Current"
    );
}
