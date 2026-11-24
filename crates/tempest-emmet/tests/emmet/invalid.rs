use super::expand_as;
use tempest_emmet::{ErrorKind, Syntax};

#[test]
fn malformed_operators_are_errors_at_their_offset() {
    let cases = [
        ("div>>p", ErrorKind::UnexpectedCharacter('>'), 4),
        ("div++p", ErrorKind::UnexpectedCharacter('+'), 4),
        (">p", ErrorKind::UnexpectedCharacter('>'), 0),
        ("^p", ErrorKind::UnexpectedCharacter('^'), 0),
        ("div^", ErrorKind::UnexpectedCharacter('^'), 3),
        ("div)", ErrorKind::UnexpectedCharacter(')'), 3),
        ("*3", ErrorKind::UnexpectedCharacter('*'), 0),
        ("p*3>", ErrorKind::UnexpectedCharacter('>'), 3),
    ];
    for (abbreviation, kind, offset) in cases {
        for syntax in [Syntax::Html, Syntax::Jsx] {
            let error = expand_as(abbreviation, syntax).unwrap_err();
            assert_eq!(
                (error.kind, error.offset),
                (kind.clone(), offset),
                "{abbreviation}"
            );
        }
    }
}

#[test]
fn empty_id_class_and_attribute_name_are_errors() {
    let cases = [
        ("div#", ErrorKind::UnexpectedCharacter('#'), 3),
        ("div.", ErrorKind::UnexpectedCharacter('.'), 3),
        ("div..x", ErrorKind::UnexpectedCharacter('.'), 3),
        ("div[=x]", ErrorKind::UnexpectedCharacter('='), 4),
        ("div[a='b]", ErrorKind::UnclosedAttributes, 3),
    ];
    for (abbreviation, kind, offset) in cases {
        let error = expand_as(abbreviation, Syntax::Html).unwrap_err();
        assert_eq!((error.kind, error.offset), (kind, offset), "{abbreviation}");
    }
}

#[test]
fn zero_and_missing_multipliers_are_invalid() {
    for abbreviation in ["div*0", "ul>li*", "div.$*0"] {
        assert_eq!(
            expand_as(abbreviation, Syntax::Html).unwrap_err().kind,
            ErrorKind::InvalidMultiplier,
            "{abbreviation}"
        );
    }
}

#[test]
fn malformed_css_abbreviations_are_errors() {
    let cases = [
        ("m-", ErrorKind::UnknownCssAbbreviation),
        ("m.", ErrorKind::UnknownCssAbbreviation),
        ("m10-", ErrorKind::UnexpectedCharacter('-')),
        ("m10++p5", ErrorKind::UnexpectedCharacter('+')),
        ("+m10", ErrorKind::UnexpectedCharacter('+')),
        ("c#zz", ErrorKind::UnknownCssAbbreviation),
    ];
    for (abbreviation, kind) in cases {
        assert_eq!(
            expand_as(abbreviation, Syntax::Css).unwrap_err().kind,
            kind,
            "{abbreviation}"
        );
    }
}

#[test]
fn element_name_starting_with_a_digit_or_hyphen_is_an_error() {
    for abbreviation in ["1", "9div", "-x", "$", "$$*2"] {
        for syntax in [Syntax::Html, Syntax::Jsx] {
            let result = expand_as(abbreviation, syntax);
            assert!(
                result.is_err(),
                "{abbreviation} ({syntax:?}) expanded to {:?}",
                result.map(|expansion| expansion.snippet().to_owned())
            );
        }
    }
    for syntax in [Syntax::Html, Syntax::Jsx] {
        assert_eq!(
            expand_as("h$*2", syntax).unwrap().text(),
            "<h1></h1>\n<h2></h2>"
        );
    }
}
