use tempest_json::{Diagnostic, Mode, SchemaSet, Severity, parse, validate};

fn check(schema: &str, source: &str) -> Vec<Diagnostic> {
    let mut schemas = SchemaSet::new();
    let id = schemas.add("urn:test", schema).unwrap();
    validate(&schemas, id, &parse(source, Mode::Json))
}

#[test]
fn diagnostics_label_offending_values_keys_and_the_opening_brace() {
    let schema = r#"{
        "properties": {
            "number": {"type": "number"},
            "choice": {"enum": [1, 2]},
            "old": {"deprecated": true, "deprecationMessage": "Use new instead"}
        },
        "required": ["number", "absent"],
        "additionalProperties": false
    }"#;
    let source = r#" { "number": "wrong", "choice": 3, "extra": true, "old": null }"#;
    let diagnostics = check(schema, source);
    let mut actual: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.keyword.unwrap(),
                &source[diagnostic.range.clone()],
                diagnostic.severity,
                diagnostic.schema_path.as_deref().unwrap(),
            )
        })
        .collect();
    actual.sort_unstable_by_key(|(keyword, ..)| *keyword);
    assert_eq!(
        actual,
        [
            (
                "additionalProperties",
                r#""extra""#,
                Severity::Error,
                "/additionalProperties"
            ),
            (
                "deprecated",
                r#""old""#,
                Severity::Warning,
                "/properties/old/deprecated"
            ),
            ("enum", "3", Severity::Error, "/properties/choice/enum"),
            ("required", "{", Severity::Error, "/required"),
            (
                "type",
                r#""wrong""#,
                Severity::Error,
                "/properties/number/type"
            ),
        ]
    );
    assert_eq!(
        diagnostics
            .iter()
            .find(|d| d.keyword == Some("deprecated"))
            .unwrap()
            .message,
        "Use new instead"
    );
}

#[test]
fn a_recovered_value_and_unterminated_key_do_not_cascade() {
    let schema = r#"{
        "properties": {"good": {"type": "integer"}, "broken": false},
        "additionalProperties": false,
        "propertyNames": {"pattern": "^[a-z]+$"},
        "maxProperties": 2
    }"#;
    let source = r#"{"good":1, "broken":, "PAR"#;
    assert!(!parse(source, Mode::Json).diagnostics().is_empty());
    assert!(check(schema, source).is_empty());
    let diagnostics = check(schema, r#"{"good":1, "BAD":1}"#);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.keyword == Some("propertyNames"))
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.keyword == Some("additionalProperties"))
    );
}

#[test]
fn references_terminate_on_the_same_instance_but_continue_at_child_locations() {
    let schema = r##"{
        "allOf": [{"$ref": "#"}],
        "properties": {
            "child": {"$ref": "#"},
            "value": {"type": "integer"}
        }
    }"##;
    let source = r#"{"child":{"child":{"value":false}}}"#;
    let diagnostics = check(schema, source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("type"));
    assert_eq!(&source[diagnostics[0].range.clone()], "false");
}

#[test]
fn acyclic_reference_chain_stops_at_the_evaluation_depth_limit() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            use std::fmt::Write;

            let mut schema = String::from(r##"{"allOf":[{"$ref":"#/definitions/a0"},{"$ref":"#/definitions/a1"}],"definitions":{"last":false"##);
            for i in 0..100_000 {
                write!(schema, r##","a{i}":{{"$ref":"#/definitions/a{}"}}"##, i + 1).unwrap();
            }
            schema.push_str(r##","a100000":{"$ref":"#/definitions/last"}}}"##);
            let diagnostics = check(&schema, "123");
            assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
            assert_eq!(diagnostics[0].severity, Severity::Warning);
            assert_eq!(diagnostics[0].range, 0..0);
            assert!(diagnostics[0].message.contains("depth limit"));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn unsupported_patterns_give_coverage_and_supported_patterns_still_apply() {
    let schema = r#"{
        "patternProperties": {"^(?![0-9]+$).+$": false, "^x": {"type": "boolean"}},
        "additionalProperties": false
    }"#;
    assert!(check(schema, r#"{"development":"./index.js"}"#).is_empty());
    let diagnostics = check(schema, r#"{"development":"./index.js","x":123}"#);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("type"));
}

#[test]
fn unevaluated_properties_follow_all_of_and_the_selected_conditional() {
    let schema = r#"{
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "allOf": [{"properties": {"kind": true}}],
        "if": {"properties": {"kind": {"const": "advanced"}}},
        "then": {"properties": {"advanced": true}},
        "else": {"properties": {"basic": true}},
        "unevaluatedProperties": false
    }"#;
    let source = r#"{"kind":"advanced","advanced":true,"basic":false}"#;
    let diagnostics = check(schema, source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("unevaluatedProperties"));
    assert_eq!(&source[diagnostics[0].range.clone()], r#""basic""#);
    assert!(check(schema, r#"{"kind":"simple","basic":true}"#).is_empty());
}

#[test]
fn modern_ref_siblings_and_ref_annotations_apply_together() {
    let schema = r##"{
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$defs": {"rule": {"properties": {"count": {"type": "integer"}}}},
        "$ref": "#/$defs/rule",
        "required": ["count"],
        "unevaluatedProperties": false
    }"##;
    assert!(check(schema, r#"{"count":1}"#).is_empty());
    assert_eq!(check(schema, r#"{"count":false}"#)[0].keyword, Some("type"));
    assert_eq!(check(schema, "{}")[0].keyword, Some("required"));
}

#[test]
fn an_unsupported_pattern_also_covers_unevaluated_properties() {
    let schema = r#"{
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "patternProperties": {"(?=x)": false},
        "unevaluatedProperties": false
    }"#;
    assert!(check(schema, r#"{"x":1,"other":true}"#).is_empty());
}

#[test]
fn regression_reference_dag_hits_the_evaluation_budget() {
    use std::{fmt::Write, sync::mpsc, time::Duration};

    let mut schema = String::from(r##"{"$ref":"#/$defs/0","$defs":{"28":true"##);
    for level in 0..28 {
        let next = level + 1;
        write!(
            schema,
            r##","{level}":{{"allOf":[{{"$ref":"#/$defs/{next}"}},{{"$ref":"#/$defs/{next}"}}]}}"##
        )
        .unwrap();
    }
    schema.push_str("}}");

    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || send.send(check(&schema, "1")).unwrap());
    let diagnostics = receive
        .recv_timeout(Duration::from_secs(5))
        .expect("28-level reference DAG exceeded the validation deadline");
    worker.join().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].message, "schema too complex to validate");
}

#[test]
fn regression_large_document_keeps_its_diagnostics() {
    let mut instance = String::from(r#"["x""#);
    for _ in 0..40_000 {
        instance.push_str(",1");
    }
    instance.push(']');
    let diagnostics = check(r#"{"items":{"type":"integer"}}"#, &instance);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].keyword, Some("type"), "{diagnostics:?}");
}
