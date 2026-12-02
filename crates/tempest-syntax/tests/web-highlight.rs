use tempest_syntax::{Highlighter, SyntaxState, Token, language_for_path};
use tempest_text::Buffer;

#[test]
fn web_highlighting_marks_selectors_declarations_and_markup() {
    use Token::{
        Attribute, Keyword, Property, PunctuationDelimiter, String, StringSpecial, Tag, Variable,
    };

    let cases: [(&str, &str, &[(&str, Token)]); 4] = [
        (
            "app.css",
            "@media screen { .card { color: #6699ff; } }",
            &[
                ("@media", Keyword),
                ("card", Property),
                ("color", Property),
                ("#", PunctuationDelimiter),
                ("6699ff", StringSpecial),
            ],
        ),
        (
            "theme.scss",
            r#"@use "tokens"; $accent: #6699ff; .card { color: $accent; }"#,
            &[
                ("@use", Keyword),
                ("card", Property),
                ("color", Property),
                ("$accent", Variable),
            ],
        ),
        (
            "legacy.less",
            "@accent: #6955c8; .card { color: @accent; }",
            &[
                ("card", Property),
                ("color", Property),
                ("@accent", Variable),
            ],
        ),
        (
            "index.html",
            r#"<main class="card">Hello</main>"#,
            &[("main", Tag), ("class", Attribute), ("card", String)],
        ),
    ];

    for (path, source, expected) in cases {
        let language = language_for_path(path).expect(path);
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let spans =
            Highlighter::new(language)
                .unwrap()
                .spans(syntax.tree(), &buffer, 0..source.len());
        for &(text, token) in expected {
            assert!(
                source.contains(text),
                "{path}: missing sample text {text:?}"
            );
            for (start, _) in source.match_indices(text) {
                let end = start + text.len();
                assert!(
                    spans
                        .iter()
                        .any(|span| span.range == (start..end) && span.token == token),
                    "{path}: {text:?} at {start} should be {token:?}; got {spans:?}"
                );
            }
        }
    }
}
