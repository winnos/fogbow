use tempest_json::{Draft, SchemaSet};

#[test]
fn regression_unused_title_annotation_does_not_affect_compilation() {
    assert_ignored_annotation(r#"{"title":42}"#);
}

#[test]
fn regression_unused_format_annotation_does_not_affect_compilation() {
    assert_ignored_annotation(r#"{"format":42}"#);
}

fn assert_ignored_annotation(schema: &str) {
    let mut set = SchemaSet::new();
    assert!(
        set.add("urn:annotations", schema).is_ok(),
        "unused annotations should be ignored: {schema}"
    );
}

#[test]
fn draft_detection_and_boolean_roots() {
    for (schema, draft) in [
        (r#"{}"#, Draft::Draft7),
        (
            r#"{"$schema":"http://json-schema.org/draft-04/schema#","id":"draft-four","minimum":3,"exclusiveMinimum":true}"#,
            Draft::Draft7,
        ),
        (
            r#"{"$schema":"http://json-schema.org/draft-06/schema#","exclusiveMaximum":4}"#,
            Draft::Draft7,
        ),
        (
            r#"{"$schema":"http://json-schema.org/draft-07/schema#"}"#,
            Draft::Draft7,
        ),
        (
            r#"{"$schema":"https://json-schema.org/draft/2019-09/schema"}"#,
            Draft::Draft2020,
        ),
        (
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema"}"#,
            Draft::Draft2020,
        ),
        ("true", Draft::Draft7),
        ("false", Draft::Draft7),
    ] {
        let mut set = SchemaSet::new();
        let id = set.add("file:///schemas/root.json", schema).unwrap();
        assert_eq!(set.draft(id), draft);
        assert_eq!(set.lookup("file:///schemas/root.json#"), Some(id));
        if schema.contains("draft-four") {
            assert_eq!(set.lookup("file:///schemas/draft-four"), Some(id));
        }
    }
}

#[test]
fn escaped_pointers_lazily_address_arbitrary_values() {
    let mut set = SchemaSet::new();
    let root = set
        .add(
            "urn:tempest:test",
            r#"{
        "definitions": {"~/é": {"type":"string"}},
        "unknown": {"data": [{"properties":{"":false}}, 1, {"type":1}]}
    }"#,
        )
        .unwrap();
    let escaped = set
        .lookup("urn:tempest:test#/definitions/~0~1%C3%A9")
        .unwrap();
    assert_ne!(root, escaped);
    assert_eq!(
        set.lookup("urn:tempest:test#%2Fdefinitions%2F~0~1é"),
        Some(escaped)
    );
    let on_demand = set
        .lookup("urn:tempest:test#/unknown/data/0/properties/")
        .unwrap();
    assert_eq!(
        set.lookup("urn:tempest:test#/unknown/data/0/properties/"),
        Some(on_demand)
    );
    assert_eq!(set.draft(on_demand), Draft::Draft7);
    for name in [
        "/unknown/data/00",
        "/unknown/data/-",
        "/unknown/data/1",
        "/unknown/data/2",
        "/definitions/~2",
        "/%FF",
    ] {
        assert_eq!(
            set.lookup(&format!("urn:tempest:test#{name}")),
            None,
            "{name}"
        );
    }
}

#[test]
fn resource_bases_scope_anchors_pointers_and_references() {
    let mut set = SchemaSet::new();
    let loaded = set
        .add(
            "https://load.test/cache/schema.json",
            r##"{
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "$id":"https://example.test/project/root.json",
        "$defs":{
            "child":{"$id":"parts/child.json","$anchor":"start",
                "$defs":{
                    "node":{"$anchor":"here","$ref":"../target.json#node"},
                    "local":{"$ref":"?view=1#/type"}
                }
            },
            "external":{"$ref":"//other.test/a/../schema.json"},
            "local":{"$ref":"parts/child.json#here"}
        }
    }"##,
        )
        .unwrap();
    assert_eq!(
        set.lookup("https://example.test/project/root.json"),
        Some(loaded)
    );
    let child = set
        .lookup("https://example.test/project/parts/child.json")
        .unwrap();
    assert_eq!(
        set.lookup("https://example.test/project/parts/child.json#start"),
        Some(child)
    );
    assert_eq!(
        set.lookup("https://example.test/project/root.json#/$defs/child"),
        Some(child)
    );
    let node = set
        .lookup("https://example.test/project/parts/child.json#here")
        .unwrap();
    assert_eq!(
        set.lookup("https://example.test/project/parts/child.json#/$defs/node"),
        Some(node)
    );
    assert_eq!(
        set.external_refs("https://load.test/cache/schema.json"),
        [
            "https://example.test/project/parts/child.json?view=1#/type",
            "https://example.test/project/target.json#node",
            "https://other.test/schema.json",
        ]
    );
}

#[test]
fn draft_seven_fragment_id_and_cross_document_targets_are_order_independent() {
    let target =
        r##"{"$id":"https://example.test/target.json","definitions":{"g":{"$id":"#goal"}}}"##;
    let source = r##"{"$ref":"https://example.test/target.json#goal","definitions":{"self":{"$ref":"#/definitions/self"}}}"##;
    for target_first in [true, false] {
        let mut set = SchemaSet::new();
        if target_first {
            set.add("file:///target.json", target).unwrap();
        }
        set.add("https://example.test/source.json", source).unwrap();
        if !target_first {
            assert_eq!(set.lookup("https://example.test/target.json#goal"), None);
            set.add("file:///target.json", target).unwrap();
        }
        let goal = set.lookup("https://example.test/target.json#goal").unwrap();
        assert_eq!(set.lookup("file:///target.json#/definitions/g"), Some(goal));
        assert!(
            set.lookup("https://example.test/source.json#/definitions/self")
                .is_some()
        );
        assert_eq!(
            set.external_refs("https://example.test/source.json"),
            ["https://example.test/target.json#goal"]
        );
    }
}

#[test]
fn failed_add_is_atomic_and_successful_replacement_invalidates_aliases() {
    let mut set = SchemaSet::new();
    let uri = "file:///schema.json";
    let old = set
        .add(uri, r#"{"$id":"old.json","definitions":{"old":true}}"#)
        .unwrap();
    let child = set.lookup("file:///old.json#/definitions/old").unwrap();
    assert_ne!(old, child);
    assert!(set.add(uri, r#"{"type":5}"#).is_err());
    assert_eq!(set.lookup(uri), Some(old));
    assert_eq!(set.lookup("file:///old.json#/definitions/old"), Some(child));

    let replacement = set.add(uri, "false").unwrap();
    assert_ne!(replacement, old);
    assert_ne!(replacement, child);
    assert_eq!(set.lookup(uri), Some(replacement));
    assert_eq!(set.lookup("file:///old.json"), None);
    assert_eq!(set.lookup("file:///old.json#/definitions/old"), None);
}

#[test]
fn reports_malformed_values_at_their_source_ranges() {
    for (text, offending) in [
        (r#"{"type": 5}"#, "5"),
        (r#"{"properties": []}"#, "[]"),
        (r#"{"properties": {"x": null}}"#, "null"),
        (r#"{"enumDescriptions":["first",false]}"#, "false"),
        (r#"{"maximum":"10"}"#, r#""10""#),
        (r#"{"required":[5]}"#, "5"),
        (r#"{"minItems":-1}"#, "-1"),
        (r#"{"$ref":null}"#, "null"),
        (r#"{"a": ,}"#, ""),
    ] {
        let mut set = SchemaSet::new();
        let error = set.add("file:///schema.json", text).unwrap_err();
        assert_eq!(error.uri, "file:///schema.json");
        assert_eq!(&text[error.range.unwrap()], offending, "{text}");
    }
}

#[test]
fn draft_seven_ignores_assertion_siblings_and_modern_draft_compiles_them() {
    let mut set = SchemaSet::new();
    let legacy =
        r##"{"$ref":"#","type":5,"description":"Local docs","definitions":{"item":true}}"##;
    set.add("urn:legacy", legacy).unwrap();
    assert!(set.lookup("urn:legacy#/definitions/item").is_some());
    let modern =
        r##"{"$schema":"https://json-schema.org/draft/2020-12/schema","$ref":"#","type":5}"##;
    let error = set.add("urn:modern", modern).unwrap_err();
    assert_eq!(&modern[error.range.unwrap()], "5");
}

#[test]
fn unsupported_patterns_do_not_fail_compilation() {
    let mut set = SchemaSet::new();
    let schema = r#"{"pattern":"(?!x)","patternProperties":{"^(?![0-9]+$)[^.][\\s\\S]*$":{"type":"string"}},"additionalProperties":false}"#;
    set.add("urn:patterns", schema).unwrap();
    assert!(set.lookup("urn:patterns#/additionalProperties").is_some());
}

#[test]
fn nesting_limit_is_a_ranged_compile_error() {
    let schema = r#"{"not":"#.repeat(1_000) + "true" + &"}".repeat(1_000);
    let mut set = SchemaSet::new();
    let error = set.add("urn:deep", &schema).unwrap_err();
    assert!(error.message.contains("nesting limit"));
    let range = error.range.unwrap();
    assert!(range.start > 0);
    assert!(schema.get(range).is_some());
}
