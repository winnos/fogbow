use std::path::Path;

use tempest_json::{
    CompletionKind, Mappings, Mode, Resolver, SchemaSource, complete, parse, validate,
};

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

#[test]
fn package_json_completion_offers_documented_keys_and_enum_values() {
    let project = Path::new("/project");
    let mut resolver = Resolver::new();
    let marked = "{\n  \"name\": \"widget\",\n  |\n}";
    let offset = marked.find('|').unwrap();
    let source = marked.replacen('|', "", 1);
    let document = parse(&source, Mode::Json);
    let resolved = resolver.resolve(
        Path::new("package.json"),
        project,
        &document,
        &Mappings::default(),
    );
    assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
    let id = resolved.schema.unwrap();
    let items = complete(resolver.schemas(), id, &document, offset);
    assert!(items.iter().all(|item| item.label != "name"));
    for key in ["version", "scripts", "dependencies", "type"] {
        let item = items
            .iter()
            .find(|item| item.label == key)
            .unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(item.kind, CompletionKind::Property);
        assert!(
            item.documentation
                .as_ref()
                .is_some_and(|doc| !doc.text.is_empty()),
            "{key} has no documentation"
        );
    }

    let marked = r#"{"name": "widget", "type": "c|"}"#;
    let offset = marked.find('|').unwrap();
    let source = marked.replacen('|', "", 1);
    let document = parse(&source, Mode::Json);
    let items = complete(resolver.schemas(), id, &document, offset);
    let module = items.iter().find(|item| item.label == "\"module\"");
    let module = module.unwrap_or_else(|| panic!("{items:?}"));
    assert_eq!(module.kind, CompletionKind::Value);
    assert_eq!(module.insert_text, r#""module""#);
    assert_eq!(&source[module.replace.clone()], r#""c""#);
    assert!(items.iter().any(|item| item.label == "\"commonjs\""));
}

#[test]
fn commented_tsconfig_with_trailing_commas_validates_cleanly_and_completes_enum_values() {
    let project = Path::new("/project");
    let mut resolver = Resolver::new();
    let marked = "{\n  // Shared settings\n  \"compilerOptions\": {\n    /* language level */\n    \"target\": \"es|2022\",\n    \"strict\": true, // always\n  },\n  \"include\": [\"src/**/*\",],\n}\n";
    let offset = marked.find('|').unwrap();
    let source = marked.replacen('|', "", 1);
    let document = parse(&source, Mode::Jsonc);
    assert!(
        document.diagnostics().is_empty(),
        "{:?}",
        document.diagnostics()
    );
    let resolved = resolver.resolve(
        Path::new("tsconfig.json"),
        project,
        &document,
        &Mappings::default(),
    );
    assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
    let id = resolved.schema.unwrap();
    let diagnostics = validate(resolver.schemas(), id, &document);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let items = complete(resolver.schemas(), id, &document, offset);
    let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
    for value in ["\"es2022\"", "\"esnext\""] {
        assert!(labels.contains(&value), "missing {value} in {labels:?}");
    }
    let es2022 = items
        .iter()
        .find(|item| item.label == "\"es2022\"")
        .unwrap();
    assert_eq!(es2022.kind, CompletionKind::Value);
    assert_eq!(&source[es2022.replace.clone()], r#""es2022""#);

    let target = source.find("\"target\"").unwrap();
    let key_items = complete(resolver.schemas(), id, &document, target + 1);
    assert!(
        key_items
            .iter()
            .any(|item| item.label == "target" && item.documentation.is_some()),
        "{:?}",
        key_items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
}

#[test]
fn the_vscode_launch_schema_flags_a_wrong_type_and_completes_request_values() {
    let mut resolver = Resolver::new();
    let root = Path::new("/project");
    let path = Path::new(".vscode/launch.json");
    let source = r#"{
        // Launch one program.
        "configurations":[{"type":"node","request":"launch","name":"Run","program":7}],
    }"#;
    let document = parse(source, Mode::Jsonc);
    assert!(document.diagnostics().is_empty());
    let resolved = resolver.resolve(path, root, &document, &Mappings::default());
    assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
    assert!(resolved.diagnostics.is_empty());
    let id = resolved.schema.unwrap();
    let diagnostics = validate(resolver.schemas(), id, &document);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("type"));
    assert_eq!(&source[diagnostics[0].range.clone()], "7");

    let items = complete(
        resolver.schemas(),
        id,
        &document,
        source.find("launch\"").unwrap(),
    );
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        [r#""launch""#, r#""attach""#]
    );
    assert!(items.iter().all(|item| {
        item.kind == CompletionKind::Value
            && item
                .documentation
                .as_ref()
                .is_some_and(|doc| !doc.text.is_empty())
    }));
}
