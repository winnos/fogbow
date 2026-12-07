use fogbow_json::{Mappings, Mode, Resolver, bundled_for_uri, complete, parse, validate};
use std::fs;
use std::path::Path;

#[test]
fn legacy_schema_uri_resolves_each_bundled_first_party_schema() {
    let root = tempfile::tempdir().unwrap();
    let mut resolver = Resolver::new();
    for name in [
        "vscode-launch.json",
        "vscode-tasks.json",
        "vscode-extensions.json",
    ] {
        let modern = format!("fogbow://schemas/{name}");
        let legacy = format!("tempest://schemas/{name}#");
        assert!(std::ptr::eq(
            bundled_for_uri(&legacy).unwrap(),
            bundled_for_uri(&modern).unwrap()
        ));
        let mut resolve = |uri| {
            let text = serde_json::json!({"$schema": uri}).to_string();
            let document = parse(&text, Mode::Json);
            let result = resolver.resolve(
                Path::new("source.json"),
                root.path(),
                &document,
                &Mappings::default(),
            );
            assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
            result.schema.unwrap()
        };
        assert_eq!(resolve(&legacy), resolve(&modern));
    }
}

#[test]
fn nested_legacy_schema_ref_resolves_for_validation_and_completion() {
    let root = tempfile::tempdir().unwrap();
    let legacy = "tempest://schemas/vscode-extensions.json";
    let canonical = "fogbow://schemas/vscode-extensions.json";
    let pointer = "#/properties/recommendations";
    fs::write(
        root.path().join("local.schema.json"),
        serde_json::json!({
            "properties": {
                "extensions": {"$ref": legacy},
                "recommendations": {"$ref": format!("{legacy}{pointer}")}
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut resolver = Resolver::new();
    let source = r#"{"$schema":"local.schema.json","extensions":{ },"recommendations":false}"#;
    let document = parse(source, Mode::Json);
    let resolved = resolver.resolve(
        Path::new("source.json"),
        root.path(),
        &document,
        &Mappings::default(),
    );
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let schema = resolved.schema.unwrap();
    let schemas = resolver.schemas();
    let diagnostics = validate(schemas, schema, &document);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("type"), "{diagnostics:?}");

    let offset = source.find("{ }").unwrap() + 1;
    assert!(
        complete(schemas, schema, &document, offset)
            .iter()
            .any(|item| item.label == "recommendations")
    );
    assert_eq!(
        schemas.lookup(&format!("{legacy}{pointer}")).unwrap(),
        schemas.lookup(&format!("{canonical}{pointer}")).unwrap()
    );
}
