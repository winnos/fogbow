use tempest_project::jsonc::{self, ConfigError, Ranged};

#[test]
fn line_and_block_comments_and_trailing_commas_parse() {
    let source = "// settings\n{ /* block\ncomment */ \"keys\": [1, 2,], } // end";
    let value = jsonc::parse("settings.json", source).unwrap();
    let array = value.as_object().unwrap().get_array("keys").unwrap();
    assert_eq!(array.elements.len(), 2);
    assert_eq!(array.elements[1].as_number_lit().unwrap().value, "2");
}

#[test]
fn comment_markers_inside_strings_are_kept() {
    let source = r#"{"url":"https://example.test/*path*/,", "escaped":"\"///*\\"}"#;
    let value = jsonc::parse("settings.json", source).unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(
        object.get_string("url").unwrap().value,
        "https://example.test/*path*/,"
    );
    assert_eq!(object.get_string("escaped").unwrap().value, "\"///*\\");
}

#[test]
fn syntax_error_reports_its_own_line_and_column() {
    let source = "{\n  /* chú thích\n     more */\n  \"x\": [1,],\n  \"y\": @\n}";
    let error = jsonc::parse("settings.json", source).unwrap_err();
    assert_eq!((error.line, error.column), (5, 8));
    assert_eq!(error.file, "settings.json");
    assert!(!error.message.is_empty());
    assert!(error.to_string().starts_with("settings.json:5:8:"));
}

#[test]
fn empty_file_is_an_error_not_an_empty_object() {
    for source in ["", " \n\t", "// just comments", "/* comment */"] {
        assert!(jsonc::parse("settings.json", source).is_err());
    }
    assert!(jsonc::parse("settings.json", "{}").is_ok());
}

#[test]
fn extensions_other_than_comments_and_trailing_commas_are_rejected() {
    for source in [
        "{key: 1}",
        "{'key': 1}",
        "[1 2]",
        "[0x10]",
        "[+1]",
        "[.5]",
        "[1.]",
        "[NaN]",
        "[Infinity]",
        r#"["\x20"]"#,
        "/* unclosed",
        "[1,,]",
        "{} {}",
    ] {
        assert!(jsonc::parse("settings.json", source).is_err(), "{source}");
    }
}

#[test]
fn validation_positions_use_nodes_after_comments_and_escaped_names() {
    let source = "{\r\n /* tiếng Việt */\r\n \"editor.font\\u0053ize\": 13\r\n}";
    let value = jsonc::parse("settings.json", source).unwrap();
    let property = &value.as_object().unwrap().properties[0];
    assert_eq!(property.name.as_str(), "editor.fontSize");
    let error = ConfigError::at("settings.json", source, property.start(), "bad setting");
    assert_eq!((error.line, error.column), (3, 2));
}

#[test]
fn byte_order_mark_file_parses() {
    let value = jsonc::parse("settings.json", "\u{feff}{\"theme\": \"dark\",}\r\n").unwrap();
    assert_eq!(
        value
            .as_object()
            .unwrap()
            .get_string("theme")
            .unwrap()
            .value,
        "dark"
    );
}

#[test]
fn crlf_files_report_crlf_lines() {
    assert!(jsonc::parse("settings.json", "{\r\n  \"theme\": \"dark\",\r\n}\r\n").is_ok());
    let error = jsonc::parse("settings.json", "{\r\n  // note\r\n  \"x\": @\r\n}").unwrap_err();
    assert_eq!((error.line, error.column), (3, 8));
}

#[test]
fn binary_like_text_is_an_error_not_a_panic() {
    for source in ["\0\0\0", "\u{fffd}\u{fffd}", "{\"a\": 1}\0"] {
        assert!(jsonc::parse("settings.json", source).is_err(), "{source:?}");
    }
}

#[test]
fn bom_ranges_still_address_the_original_source() {
    let source = "\u{feff}{\"a\":[1,true,null,{\"b\":\"value\"}]}";
    let value = jsonc::parse("settings.json", source).unwrap();
    assert_eq!(value.text(source), &source[3..]);
    let property = &value.as_object().unwrap().properties[0];
    assert_eq!(property.name.text(source), "\"a\"");
    let elements = &property.value.as_array().unwrap().elements;
    for (element, expected) in elements
        .iter()
        .zip(["1", "true", "null", "{\"b\":\"value\"}"])
    {
        assert_eq!(element.text(source), expected);
    }
    let nested = &elements[3].as_object().unwrap().properties[0];
    assert_eq!(nested.text(source), "\"b\":\"value\"");
    assert_eq!(nested.name.text(source), "\"b\"");
    assert_eq!(nested.value.text(source), "\"value\"");
    let error = ConfigError::at("settings.json", source, property.start(), "bad property");
    assert_eq!((error.line, error.column), (1, 2));
    let error = jsonc::parse("settings.json", "\u{feff}{\n\"a\": @}").unwrap_err();
    assert_eq!((error.line, error.column), (2, 6));
    assert!(jsonc::parse("settings.json", "\u{feff}\u{feff}{}").is_err());
}
