use std::fs;

use fogbow_frameworks::{CONFIG_PATH, Framework, Frameworks};

#[test]
fn legacy_config_supplies_rules_until_the_current_file_exists() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(".tempest/frameworks.json");
    let current = root.join(CONFIG_PATH);
    let file = root.join("src/main.ts");
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(
        legacy,
        r#"{"frameworks":[{"files":["src/**"],"framework":"angular"}]}"#,
    )
    .unwrap();
    assert_eq!(
        Frameworks::load(root)
            .unwrap()
            .resolve(&file)
            .unwrap()
            .unwrap()
            .framework,
        Framework::Angular
    );

    fs::create_dir(current.parent().unwrap()).unwrap();
    fs::write(
        current,
        r#"{"frameworks":[{"files":["src/**"],"framework":"vue"}]}"#,
    )
    .unwrap();
    assert_eq!(
        Frameworks::load(root)
            .unwrap()
            .resolve(&file)
            .unwrap()
            .unwrap()
            .framework,
        Framework::Vue
    );
}
