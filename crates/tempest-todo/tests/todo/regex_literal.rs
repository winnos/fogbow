use super::{scan, texts};

#[test]
#[ignore = "PRODUCT BUG: a quote inside a JS regex literal opens a string and hides the comment after it"]
fn quote_in_a_regex_literal_does_not_hide_a_later_comment() {
    let source = "const escaped = text.replace(/'/g, \"\\\\'\"); // TODO: handle backticks";
    assert_eq!(texts(&scan("a.ts", source)), ["TODO: handle backticks"]);
}

#[test]
#[ignore = "PRODUCT BUG: a quote inside a JS regex literal makes string contents look like a comment"]
fn quote_in_a_regex_literal_does_not_turn_a_string_into_a_comment() {
    let source = r#"const quote = /"/; const url = "// TODO: not a comment";"#;
    assert!(scan("a.ts", source).is_empty());
}
