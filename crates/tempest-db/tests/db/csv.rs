use proptest::prelude::*;
use tempest_db::{CsvError, CsvReader, CsvWriter, Value};

fn encode(columns: &[&str], rows: &[Vec<Value>]) -> Vec<u8> {
    let mut output = Vec::new();
    let columns = columns
        .iter()
        .map(|column| (*column).into())
        .collect::<Vec<_>>();
    let mut writer = CsvWriter::new(&mut output, &columns).unwrap();
    for row in rows {
        writer.write_row(row).unwrap();
    }
    output
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

#[test]
fn null_is_an_unquoted_empty_field_and_empty_text_is_quoted() {
    let output = encode(&["a", "b"], &[vec![Value::Null, text("")]]);
    assert_eq!(output, b"a,b\r\n,\"\"\r\n");
    let mut reader = CsvReader::new(output.as_slice()).unwrap();
    assert_eq!(
        reader.read_row().unwrap(),
        Some(vec![None, Some("".into())])
    );
}

#[test]
fn fields_with_delimiters_quotes_and_newlines_are_quoted() {
    let output = encode(
        &["label"],
        &[vec![text("a,b")], vec![text("a\"b")], vec![text("a\rb\nc")]],
    );
    assert_eq!(output, b"label\r\n\"a,b\"\r\n\"a\"\"b\"\r\n\"a\rb\nc\"\r\n");
    let mut reader = CsvReader::new(output.as_slice()).unwrap();
    for expected in ["a,b", "a\"b", "a\rb\nc"] {
        assert_eq!(
            reader.read_row().unwrap(),
            Some(vec![Some(expected.into())])
        );
    }
}

#[test]
fn leading_and_trailing_spaces_survive() {
    let output = encode(&["label"], &[vec![text(" lead")], vec![text("trail ")]]);
    assert_eq!(output, b"label\r\n\" lead\"\r\n\"trail \"\r\n");
    let mut reader = CsvReader::new(output.as_slice()).unwrap();
    for expected in [" lead", "trail "] {
        assert_eq!(
            reader.read_row().unwrap(),
            Some(vec![Some(expected.into())])
        );
    }
}

#[test]
fn bytes_are_written_as_base64() {
    let output = encode(
        &["blob"],
        &[vec![Value::Bytes(vec![0, 255])], vec![Value::Bytes(vec![])]],
    );
    assert_eq!(output, b"blob\r\nAP8=\r\n\"\"\r\n");
}

#[test]
fn a_row_with_the_wrong_field_count_is_an_error() {
    for (input, actual) in [(b"a,b\na".as_slice(), 1), (b"a,b\na,b,c", 3)] {
        let mut reader = CsvReader::new(input).unwrap();
        assert!(matches!(
            reader.read_row(),
            Err(CsvError::FieldCount { expected: 2, actual: found }) if found == actual
        ));
    }
}

#[test]
fn an_unterminated_quote_is_an_error() {
    let mut reader = CsvReader::new(b"a\r\n\"unclosed\r\n".as_slice()).unwrap();
    assert!(matches!(
        reader.read_row(),
        Err(CsvError::UnterminatedQuote)
    ));
}

#[test]
fn a_single_column_null_row_round_trips() {
    let output = encode(&["single"], &[vec![Value::Null]]);
    assert_eq!(output, b"single\r\n\r\n");
    let mut reader = CsvReader::new(output.as_slice()).unwrap();
    assert_eq!(reader.read_row().unwrap(), Some(vec![None]));
    assert_eq!(reader.read_row().unwrap(), None);
}

#[test]
fn a_header_only_file_is_zero_rows() {
    for input in [b"single".as_slice(), b"single\n", b"single\r\n"] {
        let mut reader = CsvReader::new(input).unwrap();
        assert_eq!(reader.columns(), ["single"]);
        assert_eq!(reader.read_row().unwrap(), None);
    }
}

#[test]
fn duplicate_header_names_are_refused() {
    assert!(matches!(
        CsvReader::new(b"a,\"a\"\r\n1,2\r\n".as_slice()),
        Err(CsvError::DuplicateColumn)
    ));
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, .. ProptestConfig::default() })]

    #[test]
    fn arbitrary_rows_round_trip(
        (width, rows) in (1..=6usize).prop_flat_map(|width| {
            let cell = prop_oneof![
                Just(None),
                Just(Some(String::new())),
                Just(Some("\"\r\n,".into())),
                any::<String>().prop_map(Some),
            ];
            (Just(width), prop::collection::vec(prop::collection::vec(cell, width), 0..=12))
        })
    ) {
        let columns: Vec<_> = (0..width).map(|index| index.to_string()).collect();
        let mut output = Vec::new();
        let mut writer = CsvWriter::new(&mut output, &columns).unwrap();
        for row in &rows {
            let values: Vec<_> = row
                .iter()
                .map(|field| field.clone().map_or(Value::Null, Value::Text))
                .collect();
            writer.write_row(&values).unwrap();
        }
        let mut reader = CsvReader::new(output.as_slice()).unwrap();
        prop_assert_eq!(reader.columns(), columns);
        for row in rows {
            prop_assert_eq!(reader.read_row().unwrap(), Some(row));
        }
        prop_assert_eq!(reader.read_row().unwrap(), None);
    }
}

#[test]
fn a_leading_utf8_bom_is_removed_before_the_csv_header() {
    for input in ["\u{feff}name\nvalue\n", "\u{feff}\"name\"\nvalue\n"] {
        let mut reader = CsvReader::new(input.as_bytes()).unwrap();
        assert_eq!(reader.columns(), ["name"]);
        assert_eq!(reader.read_row().unwrap(), Some(vec![Some("value".into())]));
    }
}
