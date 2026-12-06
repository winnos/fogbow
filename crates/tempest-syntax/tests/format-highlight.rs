use tempest_syntax::{Highlighter, SyntaxState, Token, language_for_path};
use tempest_text::Buffer;

fn assert_highlights(path: &str, source: &str, expected: &[(&str, Token)]) {
    let language = language_for_path(path).unwrap();
    let buffer = Buffer::new(source);
    let syntax = SyntaxState::new(language, &buffer).unwrap();
    assert!(!syntax.tree().root_node().has_error());
    let spans = Highlighter::new(language)
        .unwrap()
        .spans(syntax.tree(), &buffer, 0..source.len());
    for &(text, token) in expected {
        let start = source.find(text).unwrap();
        let end = start + text.len();
        assert!(
            spans.iter().any(|span| span.range.start <= start
                && span.range.end >= end
                && span.token == token),
            "{path}: {text:?} should be {token:?}; got {spans:?}"
        );
    }
}

#[test]
fn toml_and_yaml_booleans_are_builtin_constants() {
    for (path, source) in [
        ("app.toml", "active = true\ndebug = false\n"),
        ("app.yaml", "active: true\ndebug: false\n"),
    ] {
        assert_highlights(
            path,
            source,
            &[
                ("true", Token::ConstantBuiltin),
                ("false", Token::ConstantBuiltin),
            ],
        );
    }
}

#[test]
fn markdown_headings_fences_and_links_are_tagged() {
    assert_highlights(
        "README.md",
        "# Training\n\n```py\nrun()\n```\n\n[guide]: ./guide.md\n",
        &[
            ("#", Token::PunctuationSpecial),
            ("Training", Token::Label),
            ("```", Token::PunctuationDelimiter),
            ("run()", Token::String),
            ("./guide.md", Token::StringSpecial),
        ],
    );
}
