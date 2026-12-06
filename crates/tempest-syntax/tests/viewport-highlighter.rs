use tempest_syntax::{Highlighter, Span, SyntaxState, Token, language_for_path, shift_spans};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

fn spans(path: &str, text: &str, range: std::ops::Range<usize>) -> Vec<Span> {
    let language = language_for_path(path).unwrap();
    let buffer = Buffer::new(text);
    let tree = SyntaxState::new(language, &buffer).unwrap();
    Highlighter::new(language)
        .unwrap()
        .spans(tree.tree(), &buffer, range)
}

fn token_at(spans: &[Span], byte: usize) -> Option<Token> {
    spans
        .iter()
        .find(|span| span.range.contains(&byte))
        .map(|span| span.token)
}

#[test]
fn rust_highlights_literals_comments_and_language_syntax() {
    let text = r#"/// documentation
#[inline]
fn example<'value>(value: &'value str) {
    // comment
    let integer = 42;
    let float = 3.5;
    println!("example", value);
}
"#;
    let language = language_for_path("a.rs").unwrap();
    assert_eq!(language.id, "rust");
    let result = spans("a.rs", text, 0..text.len());
    for (needle, offset, expected) in [
        ("fn", 0, Token::Keyword),
        ("\"example\"", 0, Token::String),
        ("// comment", 0, Token::Comment),
        ("documentation", 0, Token::Comment),
        ("42", 0, Token::Number),
        ("3.5", 0, Token::Number),
        ("println!", 0, Token::Function),
        ("inline", 0, Token::Attribute),
        ("'value", 1, Token::Label),
    ] {
        let start = text.find(needle).unwrap();
        assert_eq!(
            token_at(&result, start + offset),
            Some(expected),
            "{needle}"
        );
    }
}

#[test]
fn spans_only_cover_requested_range() {
    let text = "/* long\n comment 😀\n more */\nconst after = 'hello';";
    let language = language_for_path("a.ts").unwrap();
    let buffer = Buffer::new(text);
    let state = SyntaxState::new(language, &buffer).unwrap();
    let mut highlighter = Highlighter::new(language).unwrap();
    for range in [
        8..20,
        1..2,
        0..text.len(),
        0..0,
        40..45,
        text.len()..text.len() + 10,
    ] {
        let result = highlighter.spans(state.tree(), &buffer, range.clone());
        for span in &result {
            assert!(!span.range.is_empty());
            assert!(span.range.start >= range.start && span.range.end <= range.end.min(text.len()));
        }
        for pair in result.windows(2) {
            assert!(pair[0].range.end <= pair[1].range.start);
        }
        if range == (8..20) {
            assert_eq!(
                result,
                vec![Span {
                    range: 8..20,
                    token: Token::Comment
                }]
            );
        }
    }
}

#[test]
fn keyword_string_comment_type_get_distinct_tokens() {
    let text =
        "// tiếng Việt\nconst count: number = 42;\nfunction greet(name: Thing) { return 'hi'; }";
    let result = spans("a.ts", text, 0..text.len());
    for (needle, expected) in [
        ("//", Token::Comment),
        ("const", Token::Keyword),
        ("number", Token::TypeBuiltin),
        ("42", Token::Number),
        ("greet", Token::Function),
        ("Thing", Token::Type),
        ("'hi'", Token::String),
    ] {
        assert_eq!(
            token_at(&result, text.find(needle).unwrap()),
            Some(expected),
            "{needle}: {result:?}"
        );
    }
    assert_eq!(
        Token::from_capture("function.method.call"),
        Token::FunctionMethod
    );
    assert_eq!(Token::from_capture("unknown.capture"), Token::Variable);
}

#[test]
fn tsx_jsx_tag_gets_tag_token() {
    let text = "const view = <div title='ok'><span>{count}</span></div>;";
    for path in ["a.tsx", "a.jsx"] {
        let result = spans(path, text, 0..text.len());
        for (index, _) in text.match_indices("div").chain(text.match_indices("span")) {
            assert_eq!(
                token_at(&result, index),
                Some(Token::Tag),
                "{path}: {result:?}"
            );
        }
        assert_eq!(
            token_at(&result, text.find("title").unwrap()),
            Some(Token::Attribute)
        );
    }
}

#[test]
fn nested_escape_and_json_key_override_enclosing_string() {
    let text = r#"{"key": "hello\nworld"}"#;
    let result = spans("a.json", text, 0..text.len());
    assert_eq!(token_at(&result, 2), Some(Token::StringSpecialKey));
    assert_eq!(
        token_at(&result, text.find("hello").unwrap()),
        Some(Token::String)
    );
    assert_eq!(
        token_at(&result, text.find("\\n").unwrap()),
        Some(Token::Escape)
    );
}

#[test]
fn unclosed_block_comment_makes_following_text_comment() {
    let language = language_for_path("a.ts").unwrap();
    let mut buffer = Buffer::new("const a = 1;\nconst b = 'text';\n");
    let mut state = SyntaxState::new(language, &buffer).unwrap();
    let mut highlighter = Highlighter::new(language).unwrap();
    let mut selection = SelectionSet::caret(0);
    for insertion in ["/*", "*/"] {
        let byte = if insertion == "/*" {
            0
        } else {
            buffer.line_to_byte(1)
        };
        let record = Transaction::new(
            vec![Change::new(byte..byte, insertion)],
            selection.clone(),
            selection.clone(),
        )
        .apply(&mut buffer, &mut selection)
        .unwrap();
        state.apply(&record);
        state.reparse(&buffer);
        let result = highlighter.spans(state.tree(), &buffer, 0..buffer.len_bytes());
        let last_const = buffer.to_string().rfind("const").unwrap();
        assert_eq!(
            token_at(&result, last_const),
            Some(if insertion == "/*" {
                Token::Comment
            } else {
                Token::Keyword
            }),
            "{result:?}"
        );
    }
}

#[test]
fn unfinished_comment_recovery_uses_error_tokens_not_literal_contents() {
    for prefix in ["", "const a = 1;\n", "function f() {\n  ", "const x = "] {
        let text = format!("{prefix}/* tiếng\nconst following = 1;");
        for path in ["a.ts", "a.jsx", "a.tsx"] {
            let result = spans(path, &text, text.find("following").unwrap()..text.len());
            assert_eq!(
                token_at(&result, text.find("following").unwrap()),
                Some(Token::Comment),
                "{path}: {text}: {result:?}"
            );
        }
    }
    for text in [
        "const x = '/*';\nconst following = 1;",
        "const x = `/*`;\nconst following = 1;",
        "// /*\nconst following = 1;",
        "/* done */ const following = 1;",
        "const x = /[/][*]/;\nconst following = 1;",
    ] {
        let result = spans("a.ts", text, 0..text.len());
        assert_eq!(
            token_at(&result, text.find("const following").unwrap()),
            Some(Token::Keyword),
            "{text}: {result:?}"
        );
    }
}

#[test]
fn shift_spans_after_insert_and_delete() {
    let mut buffer = Buffer::new("const x = 'hello';\n");
    let mut selection = SelectionSet::caret(0);
    let mut result = spans("a.ts", &buffer.to_string(), 0..buffer.len_bytes());
    let record = Transaction::new(
        vec![Change::new(0..0, "// 😀\n"), Change::new(11..11, "tiếng ")],
        selection.clone(),
        selection.clone(),
    )
    .apply(&mut buffer, &mut selection)
    .unwrap();
    shift_spans(&mut result, &record);
    let text = buffer.to_string();
    assert_eq!(
        token_at(&result, text.find("const").unwrap()),
        Some(Token::Keyword)
    );
    assert_eq!(
        token_at(&result, text.find("tiếng").unwrap()),
        Some(Token::String)
    );
    let start = text.find("'tiếng").unwrap();
    let end = text.rfind('\'').unwrap() + 1;
    let record = Transaction::new(
        vec![Change::new(start..end, "")],
        selection.clone(),
        selection.clone(),
    )
    .apply(&mut buffer, &mut selection)
    .unwrap();
    shift_spans(&mut result, &record);
    assert!(!result.iter().any(|span| span.token == Token::String));
    assert!(
        result
            .iter()
            .all(|span| span.range.end <= buffer.len_bytes())
    );
    for pair in result.windows(2) {
        assert!(pair[0].range.end <= pair[1].range.start);
    }
}

#[test]
fn replacing_multiple_tokens_drops_deleted_colours_without_overlaps() {
    let mut buffer = Buffer::new("const x = 'hello';\n");
    let mut selection = SelectionSet::caret(0);
    let mut result = spans("a.ts", &buffer.to_string(), 0..buffer.len_bytes());
    let record = Transaction::new(
        vec![Change::new(0..17, "let y = true;")],
        selection.clone(),
        selection.clone(),
    )
    .apply(&mut buffer, &mut selection)
    .unwrap();
    shift_spans(&mut result, &record);
    assert!(!result.iter().any(|span| span.range.start < 13));
    for pair in result.windows(2) {
        assert!(pair[0].range.end <= pair[1].range.start);
    }
}

#[test]
fn jsonc_comments_are_comment_tokens_and_a_trailing_comma_keeps_its_neighbours_coloured() {
    let text = "{\n  // leading\n  \"key\": [42, /* trailing */],\n}";
    assert!(language_for_path("a.jsonc").is_some());
    let result = spans("a.jsonc", text, 0..text.len());
    for (needle, expected) in [
        ("// leading", Token::Comment),
        ("\"key\"", Token::StringSpecialKey),
        ("42", Token::Number),
        ("/* trailing */", Token::Comment),
    ] {
        assert_eq!(
            token_at(&result, text.find(needle).unwrap()),
            Some(expected)
        );
    }
}

#[test]
fn json5_unquoted_keys_single_quotes_hex_and_trailing_commas_highlight_without_error_spans() {
    let text =
        "{ /* lead 😀 */ unquoted: 'single', 'quoted': 0x1F, true /* name */: false, list: [1,], }";
    assert!(language_for_path("a.json5").is_some());
    let result = spans("a.json5", text, 0..text.len());
    for (needle, expected) in [
        ("/* lead 😀 */", Token::Comment),
        ("unquoted", Token::StringSpecialKey),
        ("'single'", Token::String),
        ("'quoted'", Token::StringSpecialKey),
        ("0x1F", Token::Number),
        ("true", Token::StringSpecialKey),
        ("false", Token::ConstantBuiltin),
        ("list", Token::StringSpecialKey),
    ] {
        let start = text.find(needle).unwrap();
        for byte in start..start + needle.len() {
            assert_eq!(token_at(&result, byte), Some(expected), "{needle}");
        }
    }
    assert_eq!(
        token_at(&result, text.find(",],").unwrap()),
        Some(Token::PunctuationDelimiter),
    );
    let start = text.find("lead").unwrap();
    assert_eq!(
        spans("a.json5", text, start..start + 4),
        [Span {
            range: start..start + 4,
            token: Token::Comment
        }],
    );
}
