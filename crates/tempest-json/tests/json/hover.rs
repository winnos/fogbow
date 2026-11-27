use tempest_json::{Hover, Mode, SchemaSet, hover, parse};

fn at(schema: &str, source: &str, needle: &str) -> Option<Hover> {
    let mut set = SchemaSet::new();
    let id = set.add("https://example.test/schema", schema).unwrap();
    hover(
        &set,
        id,
        &parse(source, Mode::Jsonc),
        source.find(needle).unwrap(),
    )
}

#[test]
fn a_key_hover_shows_the_title_and_markdown_description() {
    let schema = r#"{"properties":{"møde":{
        "title":"Run mode", "description":"Plain fallback", "markdownDescription":"Select a **mode**."
    }}}"#;
    let source = r#"{"møde":"watch"}"#;
    let result = at(schema, source, "ø").unwrap();
    assert_eq!(&source[result.range], r#""møde""#);
    assert_eq!(result.markdown, "**Run mode**\n\nSelect a **mode**.");
}

#[test]
fn a_value_hover_uses_the_property_schema_and_the_enum_literal_description() {
    let schema = r#"{"properties":{"mode":{
        "description":"Choose a mode.", "enum":["once","watch"],
        "enumDescriptions":["Run once.","Keep watching."],
        "markdownEnumDescriptions":["Run **once**.","Keep **watching**."]
    }, "params": {
        "enum":[{"a": 1, "b": 2}], "enumDescriptions":["Both parameters."]
    }}}"#;
    let source = r#"{"mode":"watch","params":{"b":2,"a":1}}"#;
    let result = at(schema, source, "watch").unwrap();
    assert_eq!(&source[result.range], r#""watch""#);
    assert_eq!(result.markdown, "Choose a mode.\n\nKeep **watching**.");
    assert_eq!(
        at(schema, source, r#"{"b":"#).unwrap().markdown,
        "Both parameters."
    );
}

#[test]
fn hover_follows_references_and_dedupes_combinator_branches() {
    let schema = r##"{"properties":{"mode":{"$ref":"#/definitions/mode"}},
        "definitions":{"mode":{
            "description":"Mode.",
            "anyOf":[{"description":"Shared description."},{"description":"Shared description."}],
            "oneOf":[{"description":"Shared description."},{"description":"Another choice."}]
        }}
    }"##;
    assert_eq!(
        at(schema, r#"{"mode":"watch"}"#, "mode").unwrap().markdown,
        "Mode.\n\nShared description.\n\nAnother choice."
    );
}

#[test]
fn a_deprecated_property_hover_includes_the_deprecation_message() {
    let schema = r#"{"properties":{
        "old":{"deprecated":true, "deprecationMessage":"Use **new** instead."},
        "older":{"deprecated":true}
    }}"#;
    let source = r#"{"old":true,"older":false}"#;
    assert_eq!(
        at(schema, source, "old").unwrap().markdown,
        "Use **new** instead."
    );
    assert_eq!(at(schema, source, "older").unwrap().markdown, "Deprecated.");
}

#[test]
fn hover_in_a_comment_or_outside_the_schema_is_none() {
    let schema = r#"{"properties":{"known":{"description":"Documented."}}}"#;
    let source = r#"{"known": /* a comment */ true, "unknown": false}"#;
    for needle in ["/*", "comment", "*/", "unknown", "false", ":"] {
        assert_eq!(at(schema, source, needle), None, "{needle}");
    }
    assert!(at(schema, source, "true").is_some());
}

#[test]
fn hover_works_with_draft_07_and_2020_12_schemas() {
    for (dialect, items) in [
        ("http://json-schema.org/draft-07/schema#", "items"),
        (
            "https://json-schema.org/draft/2020-12/schema",
            "prefixItems",
        ),
    ] {
        let schema = format!(
            r#"{{"$schema":"{dialect}", "{items}":[{{"description":"First."}},{{"description":"Second."}}]}}"#
        );
        let source = r#"["abc","def"]"#;
        let result = at(&schema, source, "def").unwrap();
        assert_eq!(&source[result.range], r#""def""#);
        assert_eq!(result.markdown, "Second.");
    }
}
