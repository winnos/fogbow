use super::*;

#[test]
fn legacy_schema_uri_resolves_generated_settings_and_keymap_schemas() {
    let root = tempfile::tempdir().unwrap();
    let worker = Mutex::default();
    for (suffix, label) in [("settings", "Fogbow settings"), ("keymap", "Fogbow keymap")] {
        let legacy = format!("tempest://schemas/{suffix}");
        let current = format!("fogbow://schemas/{suffix}");
        let validate = |uri: &str| {
            let document = serde_json::json!({"$schema": uri}).to_string();
            Request {
                root: root.path().to_owned(),
                path: root.path().join("sample.json"),
                dialect: JsonDialect::Json,
                trusted: false,
                configuration: Arc::new(Configuration::default()),
            }
            .validate(&worker, &document)
        };
        let loaded = validate(&legacy);
        assert_eq!(loaded.status.as_ref().unwrap().label(), label);
        assert_eq!(
            loaded.schema.unwrap().id,
            validate(&current).schema.unwrap().id
        );
        assert_eq!(
            schema_target(&legacy, None).as_deref(),
            Some(current.as_str())
        );
    }
}
