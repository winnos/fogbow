use std::path::Path;

use tempest_json::{Mappings, Mode, Resolver, SchemaSource, complete, parse, validate};

#[test]
fn tsconfig_completion_and_validation_share_the_resolved_catalogue_schema() {
    let project = Path::new("/project");
    let path = project.join("tsconfig.json");
    let mappings = Mappings::default();
    let mut resolver = Resolver::new();
    let source = r#"{"compilerOptions": {"#;
    let open = parse(source, Mode::Jsonc);
    let resolved = resolver.resolve(&path, project, &open, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
    assert!(resolved.diagnostics.is_empty());
    let id = resolved.schema.unwrap();
    let items = complete(resolver.schemas(), id, &open, source.len());
    let strict = items.iter().find(|item| item.label == "strict").unwrap();
    let documentation = strict.documentation.as_ref().unwrap();
    assert!(documentation.markdown && !documentation.text.is_empty());

    let source = r#"{"compilerOptions": {"strict":true, ""#;
    let open = parse(source, Mode::Jsonc);
    let items = complete(resolver.schemas(), id, &open, source.len());
    assert!(!items.is_empty());
    assert!(items.iter().all(|item| item.label != "strict"));
    let source = r#"{"compilerOptions":{"strict":"yes"}}"#;
    let document = parse(source, Mode::Jsonc);
    let diagnostics = validate(resolver.schemas(), id, &document);
    assert!(
        diagnostics
            .iter()
            .any(|d| &source[d.range.clone()] == r#""yes""#),
        "{diagnostics:?}"
    );
}

#[test]
fn package_eslint_and_prettier_have_the_expected_offline_diagnostics() {
    let project = Path::new("/project");
    let mut resolver = Resolver::new();
    let mappings = Mappings::default();
    for (filename, text, invalid_value) in [
        ("package.json", r#"{"name":5}"#, Some("5")),
        (
            "package.json",
            r#"{"name":"widget","exports":{".":{"development":"./development.js","default":"./index.js"}}}"#,
            None,
        ),
        (
            "package.json",
            r#"{"name":"widget","exports":{"development":"./development.js","default":"./index.js"}}"#,
            None,
        ),
        (
            ".eslintrc.json",
            r#"{"rules":{"@typescript-eslint/no-explicit-any":"warn"}}"#,
            None,
        ),
        (".prettierrc", r#"{"semi":false}"#, None),
    ] {
        let doc = parse(text, Mode::Jsonc);
        assert!(doc.diagnostics().is_empty(), "{filename}");
        let resolved = resolver.resolve(Path::new(filename), project, &doc, &mappings);
        assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
        assert!(resolved.diagnostics.is_empty(), "{resolved:?}");
        let diagnostics = validate(resolver.schemas(), resolved.schema.unwrap(), &doc);
        if let Some(value) = invalid_value {
            assert!(
                diagnostics.iter().any(|d| &text[d.range.clone()] == value),
                "{diagnostics:?}"
            );
        } else {
            assert!(diagnostics.is_empty(), "{filename}: {diagnostics:?}");
        }
    }
}
