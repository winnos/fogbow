use tempest_json::{TokenKind, tokenize};

#[test]
fn tokens_cover_every_kind_with_byte_ranges() {
    use TokenKind::*;
    let pieces = [
        ("\u{feff} ", Whitespace),
        ("{", LBrace),
        ("潮", Identifier),
        (":", Colon),
        ("[", LBracket),
        ("'🎐'", String),
        (",", Comma),
        ("0xFF", Number),
        (",", Comma),
        ("true", True),
        (",", Comma),
        ("false", False),
        (",", Comma),
        ("null", Null),
        ("]", RBracket),
        ("}", RBrace),
        ("/*a*/", BlockComment),
        ("//b", LineComment),
        ("\r\n", Whitespace),
        ("@", Unknown),
    ];
    let source = pieces.map(|(text, _)| text).concat();
    let (tokens, diagnostics) = tokenize(&source);
    assert_eq!(tokens.len(), pieces.len());
    let mut start = 0;
    for (token, (raw, kind)) in tokens.iter().zip(pieces) {
        assert_eq!(token.kind, kind);
        assert_eq!(token.range, start..start + raw.len());
        assert_eq!(&source[token.range.clone()], raw);
        start += raw.len();
    }
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].range, source.len() - 1..source.len());
}

#[test]
fn superset_numbers_escapes_and_identifiers() {
    let source =
        "+.5 3. -0Xff Infinity -Infinity +NaN .1e+2 'one\\\r\ntwo\\x21\\u0021' \\u0061β́ $π Ⅷ‌";
    let (tokens, diagnostics) = tokenize(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let kinds: Vec<_> = tokens
        .iter()
        .filter_map(|token| (token.kind != TokenKind::Whitespace).then_some(token.kind))
        .collect();
    assert_eq!(kinds[..7], [TokenKind::Number; 7]);
    assert_eq!(kinds[7], TokenKind::String);
    assert_eq!(kinds[8..], [TokenKind::Identifier; 3]);
}

#[test]
fn malformed_input_has_one_diagnostic_per_bad_token_and_still_tiles() {
    for (source, bad, kind) in [
        ("'🎐\nfalse", "'🎐", TokenKind::String),
        (" {}\n/* no end", "/* no end", TokenKind::BlockComment),
        (r#"["\xQ"]"#, r#""\xQ""#, TokenKind::String),
        ("[1e+, 2]", "1e+", TokenKind::Number),
        ("[01]", "01", TokenKind::Number),
        ("[🎐]", "🎐", TokenKind::Unknown),
        (r"{\u0031bad: 0}", r"\u0031bad", TokenKind::Identifier),
    ] {
        let (tokens, diagnostics) = tokenize(source);
        assert_eq!(diagnostics.len(), 1, "{source}");
        assert_eq!(&source[diagnostics[0].range.clone()], bad);
        let mut end = 0;
        for token in tokens {
            assert_eq!(token.range.start, end);
            assert!(!token.range.is_empty());
            if token.range == diagnostics[0].range {
                assert_eq!(token.kind, kind);
            }
            end = token.range.end;
        }
        assert_eq!(end, source.len());
    }
    assert_eq!(tokenize(""), (vec![], vec![]));
}
