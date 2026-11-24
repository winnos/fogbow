use tempest_db::{JsonError, JsonWriter, Value, read_json};

fn encode(columns: &[&str], rows: &[Vec<Value>]) -> String {
    let mut output = Vec::new();
    let columns: Vec<_> = columns.iter().map(|name| (*name).into()).collect();
    let mut writer = JsonWriter::new(&mut output, &columns).unwrap();
    for row in rows {
        writer.write_row(row).unwrap();
    }
    writer.finish().unwrap();
    String::from_utf8(output).unwrap()
}

#[test]
fn objects_keep_the_column_order() {
    let output = encode(
        &["z", "a"],
        &[
            vec![Value::Int(1), Value::Int(2)],
            vec![Value::Int(3), Value::Int(4)],
        ],
    );
    assert_eq!(output, r#"[{"z":1,"a":2},{"z":3,"a":4}]"#);
    assert_eq!(
        read_json(output.as_bytes()).unwrap(),
        [
            vec![("z".into(), Value::Int(1)), ("a".into(), Value::Int(2))],
            vec![("z".into(), Value::Int(3)), ("a".into(), Value::Int(4))]
        ]
    );
}

#[test]
fn null_integers_reals_and_text_map_to_json_types() {
    let rows = [vec![
        Value::Null,
        Value::Int(i64::MAX),
        Value::Real(0.125),
        Value::Text("123".into()),
    ]];
    let output = encode(&["n", "i", "r", "t"], &rows);
    assert_eq!(
        output,
        r#"[{"n":null,"i":9223372036854775807,"r":0.125,"t":"123"}]"#
    );
    let decoded: Vec<_> = read_json(output.as_bytes())
        .unwrap()
        .pop()
        .unwrap()
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    assert_eq!(decoded, rows[0]);
}

#[test]
fn non_finite_reals_become_strings() {
    let output = encode(
        &["nan", "pos", "neg"],
        &[vec![
            Value::Real(f64::NAN),
            Value::Real(f64::INFINITY),
            Value::Real(f64::NEG_INFINITY),
        ]],
    );
    assert_eq!(output, r#"[{"nan":"NaN","pos":"inf","neg":"-inf"}]"#);
}

#[test]
fn bytes_become_base64_strings() {
    let output = encode(
        &["binary", "empty"],
        &[vec![Value::Bytes(vec![0, 255]), Value::Bytes(vec![])]],
    );
    assert_eq!(output, r#"[{"binary":"AP8=","empty":""}]"#);
}

#[test]
fn duplicate_column_names_are_refused() {
    let mut output = Vec::new();
    assert!(matches!(
        JsonWriter::new(&mut output, &["a".into(), "a".into()]),
        Err(JsonError::DuplicateColumn)
    ));
    assert!(output.is_empty());
    assert!(matches!(
        read_json(br#"[{"a":1,"a":2}]"#.as_slice()),
        Err(JsonError::DuplicateColumn)
    ));
}

#[test]
fn an_empty_result_is_an_empty_array() {
    let output = encode(&["a"], &[]);
    assert_eq!(output, "[]");
    assert!(read_json(output.as_bytes()).unwrap().is_empty());
}

#[test]
fn a_top_level_value_that_is_not_an_array_of_objects_is_an_error() {
    for input in ["{}", "null", "[1]", "[[]]", "[{},null]"] {
        assert!(matches!(
            read_json(input.as_bytes()),
            Err(JsonError::InvalidJson { .. })
        ));
    }
}
