use fogbow_syntax::{JsonDialect, json_dialect};

#[test]
fn legacy_dialect_matches_current_project_config_rules() {
    assert_eq!(
        json_dialect(".tempest/run.json", None),
        Some(JsonDialect::Jsonc)
    );
    assert_eq!(
        json_dialect(".tempest/other.json", None),
        Some(JsonDialect::Json)
    );
    assert_eq!(
        json_dialect(".tempest/.devcontainer.json", None),
        Some(JsonDialect::Json)
    );
}
