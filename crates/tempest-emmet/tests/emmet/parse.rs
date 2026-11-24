use super::{expand_as, html};
use tempest_emmet::{EmmetError, ErrorKind, Syntax};

#[test]
fn child_sibling_and_climb_build_the_expected_tree() {
    assert_eq!(
        html("main>section>div+p^aside^^footer").text(),
        "<main>\n  <section>\n    <div></div>\n    <p></p>\n  </section>\n  <aside></aside>\n</main>\n<footer></footer>"
    );
}

#[test]
fn climb_past_the_root_stays_at_the_root() {
    assert_eq!(
        html("div>p^^^^aside").text(),
        "<div>\n  <p></p>\n</div>\n<aside></aside>"
    );
}

#[test]
fn group_multiplication_repeats_the_whole_group() {
    assert_eq!(
        html("ul>(li.row$>span{Item $}+em{!})*2+li.end").text(),
        "<ul>\n  <li class=\"row1\"><span>Item 1</span><em>!</em></li>\n  <li class=\"row2\"><span>Item 2</span><em>!</em></li>\n  <li class=\"end\"></li>\n</ul>"
    );
    assert_eq!(
        html("(section>p{copy}+p{note})*2").text(),
        "<section>\n  <p>copy</p>\n  <p>note</p>\n</section>\n<section>\n  <p>copy</p>\n  <p>note</p>\n</section>"
    );
}

#[test]
fn attributes_accept_quoted_unquoted_and_bare_names() {
    let expansion =
        html(r#"button[type=submit title="two words" data-label='another pair' disabled]"#);
    assert_eq!(
        expansion.snippet(),
        r#"<button type="submit" title="two words" data-label="another pair" disabled="${1}">${2}</button>"#
    );
    assert_eq!(
        html("a[href='/docs' data-title='say \"hello\"']{Read}").text(),
        r#"<a href="/docs" data-title="say &quot;hello&quot;">Read</a>"#
    );
}

#[test]
fn text_node_keeps_braces_content_verbatim() {
    assert_eq!(
        html("p>{  héllo + [world] {nested}  }+em{!}").text(),
        "<p>  héllo + [world] {nested}  <em>!</em></p>"
    );
    assert_eq!(
        expand_as("p{unfinished", Syntax::Html).unwrap_err(),
        EmmetError {
            kind: ErrorKind::UnclosedText,
            offset: 1
        }
    );
}

#[test]
fn unclosed_group_reports_its_offset() {
    assert_eq!(
        expand_as("é>(p+span", Syntax::Html).unwrap_err(),
        EmmetError {
            kind: ErrorKind::UnclosedGroup,
            offset: 3
        }
    );
}

#[test]
fn unclosed_attribute_list_is_an_error() {
    for abbreviation in ["div[class=x", "div[title=\"unterminated]"] {
        assert_eq!(
            expand_as(abbreviation, Syntax::Html).unwrap_err(),
            EmmetError {
                kind: ErrorKind::UnclosedAttributes,
                offset: 3
            }
        );
    }
}

#[test]
fn multiplier_without_a_number_is_an_error() {
    for abbreviation in ["div*", "div*0", "div*-1", "(a)*x"] {
        assert_eq!(
            expand_as(abbreviation, Syntax::Html).unwrap_err(),
            EmmetError {
                kind: ErrorKind::InvalidMultiplier,
                offset: 3
            }
        );
    }
}

#[test]
fn multiplier_overflowing_usize_is_invalid_multiplier() {
    let count = format!("{}0", usize::MAX);
    for abbreviation in [format!("div*{count}"), format!("(a)*{count}")] {
        assert_eq!(
            expand_as(&abbreviation, Syntax::Html).unwrap_err(),
            EmmetError {
                kind: ErrorKind::InvalidMultiplier,
                offset: 3
            }
        );
    }
}

#[test]
fn empty_abbreviation_is_an_error() {
    for syntax in [Syntax::Html, Syntax::Jsx, Syntax::Css] {
        assert_eq!(
            expand_as("", syntax).unwrap_err(),
            EmmetError {
                kind: ErrorKind::Empty,
                offset: 0
            }
        );
    }
}

#[test]
fn dangling_operator_is_an_error() {
    for operator in ['>', '+', '^'] {
        assert_eq!(
            expand_as(&format!("div{operator}"), Syntax::Html).unwrap_err(),
            EmmetError {
                kind: ErrorKind::UnexpectedCharacter(operator),
                offset: 3
            }
        );
    }
    assert_eq!(
        expand_as("(div+)", Syntax::Html).unwrap_err(),
        EmmetError {
            kind: ErrorKind::UnexpectedCharacter('+'),
            offset: 4
        }
    );
}
