use std::fs;

use fogbow_plugins::{Notice, PluginId, REQUIRED_FILE, suggestions};

use crate::support::PluginDirs;

#[test]
fn legacy_config_reports_required_plugins_and_the_read_path() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(".tempest/plugins.json");
    let current = root.join(REQUIRED_FILE);
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, r#"{"required":["acme.legacy"]}"#).unwrap();
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(root, &registry),
        (
            vec![Notice::NotInstalled {
                id: PluginId::parse("acme.legacy").unwrap()
            }],
            vec![],
        )
    );

    fs::write(&legacy, "{").unwrap();
    assert!(
        suggestions(root, &registry).1[0]
            .to_string()
            .contains(".tempest/plugins.json")
    );

    fs::create_dir(current.parent().unwrap()).unwrap();
    fs::write(current, r#"{"required":[]}"#).unwrap();
    assert_eq!(suggestions(root, &registry), (vec![], vec![]));
}
