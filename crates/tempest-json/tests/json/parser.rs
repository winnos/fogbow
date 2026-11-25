use tempest_json::{LineIndex, Mode, NodeKind, Severity, parse};

#[test]
fn narrow_modes_report_the_offending_tokens() {
    for (source, offending, jsonc_accepts) in [
        (r#"{"x": /* comment */ 3}"#, "/* comment */", true),
        (r#"{"x": 3, }"#, ",", true),
        (r#"{"x": 'b'}"#, "'b'", false),
        (r#"{x: 3}"#, "x", false),
        (r#"{"x": 0xF}"#, "0xF", false),
        (r#"{"x": -Infinity}"#, "-Infinity", false),
        (r#"{"x": +3}"#, "+3", false),
        (r#"{"x": -.5}"#, "-.5", false),
        (r#"{"x": 3.e3}"#, "3.e3", false),
        (r#"{"x": "\x41"}"#, r#""\x41""#, false),
        ("{\"x\": \"line\\\nend\"}", "\"line\\\nend\"", false),
        ("{\u{a0}\"x\":true}", "\u{a0}", false),
    ] {
        for mode in [Mode::Json, Mode::Jsonc, Mode::Json5] {
            let document = parse(source, mode);
            assert_eq!(document.mode(), mode);
            assert_eq!(document.root().unwrap().kind(), NodeKind::Object);
            let errors: Vec<_> = document
                .diagnostics()
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .collect();
            if mode == Mode::Json5 || (mode == Mode::Jsonc && jsonc_accepts) {
                assert!(errors.is_empty(), "{source:?} {errors:?}");
            } else {
                assert_eq!(errors.len(), 1, "{source:?} {errors:?}");
                assert_eq!(&source[errors[0].range.clone()], offending);
            }
        }
    }
}

#[test]
fn decoded_strings_keys_and_numeric_source() {
    let source =
        "{\\u0061: -0X2f, '🎐': 'a\\v\\\r\nb\\uD83C\\uDF90\\q\\🎐', true: .5, NaN: NaN, x: -0}";
    let doc = parse(source, Mode::Json5);
    assert!(doc.diagnostics().is_empty(), "{:?}", doc.diagnostics());
    let root = doc.root().unwrap();
    let a = root.get("a").unwrap();
    assert_eq!(&source[a.key_range()], "\\u0061");
    assert_eq!(a.value().number(), Some(-47.0));
    assert_eq!(a.value().number_text(), Some("-0X2f"));
    assert_eq!(
        root.get("🎐").unwrap().value().string().unwrap(),
        "a\u{b}b🎐q🎐"
    );
    assert_eq!(root.get("true").unwrap().value().number(), Some(0.5));
    assert!(root.get("NaN").unwrap().value().number().unwrap().is_nan());
    assert!(
        root.get("x")
            .unwrap()
            .value()
            .number()
            .unwrap()
            .is_sign_negative()
    );
}

#[test]
fn byte_ranges_and_duplicate_keys() {
    let source = "\u{feff}{\"🎐\": [null, {\"b\": false}], \"🎐\":true}";
    let doc = parse(source, Mode::Json);
    let root = doc.root().unwrap();
    assert_eq!(root.range(), 3..source.len());
    assert_eq!(doc.diagnostics().len(), 1);
    assert_eq!(doc.diagnostics()[0].severity, Severity::Warning);
    let latest = root.get("🎐").unwrap();
    assert_eq!(latest.key_range(), doc.diagnostics()[0].range);
    assert_eq!(latest.value().boolean(), Some(true));
    assert_eq!(LineIndex::new(source).position(3).utf16_column, 0);
    let inner = doc.node_at(source.find("false").unwrap() + 1).unwrap();
    assert_eq!(inner.boolean(), Some(false));
    assert_eq!(inner.parent().unwrap().kind(), NodeKind::Object);
    assert_eq!(
        inner.parent().unwrap().parent().unwrap().kind(),
        NodeKind::Array
    );
    assert_eq!(&source[latest.range()], "\"🎐\":true");
    assert!(doc.node_at(source.len()).is_none());
}
