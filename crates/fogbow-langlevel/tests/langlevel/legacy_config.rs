use std::fs;

use fogbow_langlevel::{CONFIG_PATH, Level, set_project_level};

use crate::Project;

#[test]
fn legacy_config_can_be_edited_without_modifying_the_original() {
    let project = Project::new();
    let legacy = project.root.join(".tempest/language-level.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    let source = r#"{"level":"es5.1","folders":{"web":"es6"}}"#;
    fs::write(&legacy, source).unwrap();
    assert_eq!(project.resolve("main.js").configured, Level::Es5_1);

    set_project_level(&project.root, None).unwrap();
    assert!(project.root.join(CONFIG_PATH).is_file());
    assert_eq!(fs::read_to_string(legacy).unwrap(), source);
    assert_eq!(project.resolve("main.js").configured, Level::Latest);
    assert_eq!(project.resolve("web/main.js").configured, Level::Es6);
}
