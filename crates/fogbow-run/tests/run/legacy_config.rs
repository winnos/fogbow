use std::fs;

use fogbow_run::{CONFIG_PATH, ConfigurationFile, load_configurations};

const LEGACY_RUN: &str = ".tempest/run.json";
const SOURCE: &str =
    r#"{"configurations":[{"name":"dev","type":"command","command":"echo dev","cwd":"."}]}"#;

#[test]
fn legacy_config_loads_and_saves_to_the_current_path() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(LEGACY_RUN);
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, SOURCE).unwrap();
    let (mut entries, mut loaded) = ConfigurationFile::load(root).unwrap();
    assert_eq!(entries[0].name, "dev");
    entries[0].name = "current".into();
    loaded.save(root, &entries).unwrap();
    assert!(root.join(CONFIG_PATH).is_file());
    assert_eq!(fs::read_to_string(legacy).unwrap(), SOURCE);
    assert_eq!(load_configurations(root).unwrap(), entries);
    loaded.save(root, &entries).unwrap();
}

#[test]
fn legacy_config_reports_the_stale_source_and_preserves_a_new_file() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(LEGACY_RUN);
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, SOURCE).unwrap();
    let (entries, mut loaded) = ConfigurationFile::load(root).unwrap();

    let changed = r#"{"configurations":[]}"#;
    fs::write(&legacy, changed).unwrap();
    assert!(
        loaded
            .save(root, &entries)
            .unwrap_err()
            .to_string()
            .contains(LEGACY_RUN)
    );
    assert_eq!(fs::read_to_string(&legacy).unwrap(), changed);
    assert!(!root.join(CONFIG_PATH).exists());

    fs::write(&legacy, SOURCE).unwrap();
    fs::write(root.join(CONFIG_PATH), SOURCE).unwrap();
    assert!(
        loaded
            .save(root, &[])
            .unwrap_err()
            .to_string()
            .contains(LEGACY_RUN)
    );
    assert_eq!(fs::read_to_string(root.join(CONFIG_PATH)).unwrap(), SOURCE);
}
