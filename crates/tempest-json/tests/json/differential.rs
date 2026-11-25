use tempest_json::{Mode, Severity, Value, parse};

pub(super) const CORPUS: &[&str] = &[
    r#"{"z": [false, null, 0, 12.25, -1e3], "a": "café \uD83C\uDF90", "b": {}}"#,
    r#"["\\", "\"", "\/", "\b\f\n\r\t", "🎐"]"#,
    "null",
    " \r\n42\t ",
    r#"{"x": /* ok */ [1, 2,], "y": true,}"#,
    "// comment\r\n[{}]",
    r#"{a: 'café', b: 0x12, c: +4, d: .5, e: 3.,}"#,
    r#"{'a': 1, b: "\x61"}"#,
    "\"x\\\n y\"",
    r#"{"key": 7 "next": }"#,
    r#"{z:}"#,
    r#"{"x": "\uD800"}"#,
    r#""\1""#,
    "\"tab\tinside\"",
    r#"{"x":01}"#,
    "1e999",
    "",
];

#[test]
fn strict_json_agrees_with_serde_json() {
    for &source in CORPUS {
        let expected = serde_json::from_str::<serde_json::Value>(source);
        let doc = parse(source, Mode::Json);
        assert_eq!(
            !doc.diagnostics()
                .iter()
                .any(|d| d.severity == Severity::Error),
            expected.is_ok(),
            "{source:?}: {:?}",
            doc.diagnostics(),
        );
        if let Ok(expected) = expected {
            assert_eq!(
                sorted(doc.root().unwrap().to_value().unwrap()),
                from_serde(expected),
                "{source:?}"
            );
        }
    }
}

#[test]
fn jsonc_and_json5_values_agree_with_jsonc_parser() {
    for (source, mode) in CORPUS[..6]
        .iter()
        .map(|source| (*source, Mode::Jsonc))
        .chain(CORPUS[..7].iter().map(|source| (*source, Mode::Json5)))
    {
        let options = jsonc_parser::ParseOptions::default();
        let expected = jsonc_parser::parse_to_serde_value::<serde_json::Value>(source, &options)
            .unwrap_or_else(|error| panic!("{source:?}: {error}"));
        let doc = parse(source, mode);
        assert!(
            doc.diagnostics().is_empty(),
            "{source:?}: {:?}",
            doc.diagnostics()
        );
        assert_eq!(
            sorted(doc.root().unwrap().to_value().unwrap()),
            from_serde(expected),
            "{source:?}"
        );
    }
}

fn from_serde(value: serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Bool(value),
        serde_json::Value::Number(value) => Value::Number(value.as_f64().unwrap()),
        serde_json::Value::String(value) => Value::String(value),
        serde_json::Value::Array(values) => {
            Value::Array(values.into_iter().map(from_serde).collect())
        }
        serde_json::Value::Object(properties) => sorted(Value::Object(
            properties
                .into_iter()
                .map(|(key, value)| (key, from_serde(value)))
                .collect(),
        )),
    }
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(sorted).collect()),
        Value::Object(mut properties) => {
            properties.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(
                properties
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        value => value,
    }
}
