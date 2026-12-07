use std::fs;

use fogbow_watchers::{RuleFile, load_rules, save_rules};

use crate::Project;

#[test]
fn legacy_config_drives_the_engine_and_is_unchanged_on_save() {
    let project = Project::new();
    let legacy = project.root.join(".tempest/watchers.json");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    let original = r#"{
        // Watch sources
        "watchers":[{"name":"Legacy","program":"tool","files":["src/**"]}]
    }"#;
    fs::write(&legacy, original).unwrap();
    assert_eq!(
        load_rules(&project.root, &project.trust).unwrap()[0].name,
        "Legacy"
    );

    let loaded = RuleFile::load(&project.root).unwrap();
    let mut rule = loaded.rules()[0].clone();
    rule.name = "Current".into();
    save_rules(&project.root, &project.trust, &loaded, &[(Some(0), rule)]).unwrap();
    assert_eq!(fs::read_to_string(legacy).unwrap(), original);
    assert!(
        fs::read_to_string(project.config())
            .unwrap()
            .contains("// Watch sources")
    );
    assert_eq!(
        load_rules(&project.root, &project.trust).unwrap()[0].name,
        "Current"
    );
}
