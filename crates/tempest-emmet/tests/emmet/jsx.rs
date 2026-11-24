use super::expand_as;
use tempest_emmet::Syntax;

#[test]
fn div_foo_in_jsx_uses_class_name_with_caret_in_the_body() {
    let expansion = expand_as("div.foo", Syntax::Jsx).unwrap();
    assert_eq!(expansion.snippet(), r#"<div className="foo">${1}</div>"#);
    assert_eq!(expansion.text(), r#"<div className="foo"></div>"#);
    assert_eq!(expansion.tab_stops()[0], 21);
}

#[test]
fn label_for_becomes_html_for() {
    let default = expand_as("label", Syntax::Jsx).unwrap();
    assert_eq!(default.snippet(), r#"<label htmlFor="${1}">${2}</label>"#);
    let explicit = expand_as("label[for=field]{Field}", Syntax::Jsx).unwrap();
    assert_eq!(explicit.text(), r#"<label htmlFor="field">Field</label>"#);
}

#[test]
fn explicit_class_attribute_becomes_class_name() {
    let expansion = expand_as("section[class=card]", Syntax::Jsx).unwrap();
    assert_eq!(
        expansion.snippet(),
        r#"<section className="card">${1}</section>"#
    );
}

#[test]
fn void_elements_self_close_in_jsx() {
    let expansion = expand_as("br+img+input", Syntax::Jsx).unwrap();
    assert_eq!(
        expansion.snippet(),
        concat!(
            "<br />\n",
            r#"<img src="${1}" alt="${2}" />"#,
            "\n",
            r#"<input type="text" />"#
        )
    );
}
