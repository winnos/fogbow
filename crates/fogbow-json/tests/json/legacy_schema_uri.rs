use fogbow_json::{Mappings, Mode, Resolver, bundled_for_uri, parse};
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
