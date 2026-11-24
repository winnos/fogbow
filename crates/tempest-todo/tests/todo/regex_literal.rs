use super::{scan, texts};

#[test]
fn quote_in_a_regex_literal_does_not_hide_a_later_comment() {
    let source = "const escaped = text.replace(/'/g, \"\\\\'\"); // TODO: handle backticks";
    assert_eq!(texts(&scan("a.ts", source)), ["TODO: handle backticks"]);
}

#[test]
fn quote_in_a_regex_literal_does_not_turn_a_string_into_a_comment() {
    let source = r#"const quote = /"/; const url = "// TODO: not a comment";"#;
    assert!(scan("a.ts", source).is_empty());
}

#[test]
fn regex_literals_and_division_keep_their_comment_boundaries() {
    let source = r#"
const ratio = total / count; // TODO: division
const simple = /[// TODO: class]/;
const escaped = /\/[']/; // TODO: after regex
if (simple.test(input)) /["]/.test(input); // TODO: after condition
function matcher() { return /["]/; } // TODO: after return
const template = `${/[}"]/.test(input) /* TODO: interpolation */}`;
"#;
    assert_eq!(
        texts(&scan("a.ts", source)),
        [
            "TODO: division",
            "TODO: after regex",
            "TODO: after condition",
            "TODO: after return",
            "TODO: interpolation",
        ]
    );
}

#[test]
fn jsx_closing_tags_keep_trailing_comments() {
    let source = "const a = <div>x</div>; // TODO: tag\nconst b = <></>; // TODO: fragment";
    assert_eq!(
        texts(&scan("a.tsx", source)),
        ["TODO: tag", "TODO: fragment"]
    );
}
