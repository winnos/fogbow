use super::{expand_as, html};
use tempest_emmet::{ErrorKind, MAX_EXPANSION_BYTES, Syntax};

#[test]
fn expansion_over_15_kb_is_refused() {
    let expansion_bytes = MAX_EXPANSION_BYTES + 1;
    let text = "x".repeat(expansion_bytes - "<div></div>".len());
    let abbreviation = format!("div{{{text}}}");
    assert_eq!(
        expand_as(&abbreviation, Syntax::Html).unwrap_err().kind,
        ErrorKind::TooLarge
    );
    let closing_braces = r"\}".repeat(MAX_EXPANSION_BYTES / 2);
    let abbreviation = format!("div{{{closing_braces}}}");
    assert_eq!(
        expand_as(&abbreviation, Syntax::Jsx).unwrap_err().kind,
        ErrorKind::TooLarge
    );
    let abbreviation = format!("m{}", "1".repeat(MAX_EXPANSION_BYTES));
    assert_eq!(
        expand_as(&abbreviation, Syntax::Css).unwrap_err().kind,
        ErrorKind::TooLarge
    );
}

#[test]
fn huge_multiplier_fails_without_expanding() {
    for abbreviation in ["div*999999999", "((em+p)*999999999)*999999999"] {
        assert_eq!(
            expand_as(abbreviation, Syntax::Html).unwrap_err().kind,
            ErrorKind::TooLarge
        );
    }
    assert_eq!(html(&format!("({{}})*{}", usize::MAX)).text(), "");
}

#[test]
fn expansion_just_under_the_limit_succeeds() {
    for target in [MAX_EXPANSION_BYTES - 1, MAX_EXPANSION_BYTES] {
        let text = "x".repeat(target - "<div></div>".len());
        let expansion = html(&format!("div{{{text}}}"));
        assert_eq!(expansion.snippet().len(), target);
        assert_eq!(expansion.text(), format!("<div>{text}</div>"));
    }
}
