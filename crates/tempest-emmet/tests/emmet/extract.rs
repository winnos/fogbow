use tempest_emmet::{Syntax, abbreviation_before};

fn check(syntax: Syntax, marked: &str, expected: Option<&str>) {
    let caret = marked.find('|').unwrap();
    let text = marked.replacen('|', "", 1);
    let range = abbreviation_before(&text, caret, syntax);
    assert_eq!(range.map(|range| &text[range]), expected, "{marked}");
}

#[test]
fn markup_keeps_groups_multipliers_and_delimited_text() {
    check(
        Syntax::Html,
        "<main>ul>li.item*3|</main>",
        Some("ul>li.item*3"),
    );
    check(
        Syntax::Html,
        "  (a[title=\"two > one\" href=/path]+p{Tiếng {Việt} and \\} text})*2|",
        Some("(a[title=\"two > one\" href=/path]+p{Tiếng {Việt} and \\} text})*2"),
    );
    check(Syntax::Html, "previous line\n  div>>|", Some("div>>"));
    check(Syntax::Html, "div |", None);
    check(Syntax::Html, " |", None);
    assert_eq!(abbreviation_before("ế", 1, Syntax::Html), None);
}

#[test]
fn jsx_separates_the_expression_wrapper_from_the_abbreviation() {
    check(Syntax::Jsx, "return (  div.foo|)", Some("div.foo"));
    check(
        Syntax::Jsx,
        "function App(){return(div.foo|);}",
        Some("div.foo"),
    );
    check(
        Syntax::Jsx,
        "const App = () => { return (div{Hi there}|); }",
        Some("div{Hi there}"),
    );
    check(Syntax::Jsx, "  <><section>#app|</section></>", Some("#app"));
    check(Syntax::Jsx, "const f = () => div.foo|", Some("div.foo"));
    check(
        Syntax::Jsx,
        "React.PropTypes.object|",
        Some("React.PropTypes.object"),
    );
}

#[test]
fn css_stops_at_rule_and_declaration_boundaries() {
    check(
        Syntax::Css,
        ".foo { color: red;  m10-20+op0.5!| }",
        Some("m10-20+op0.5!"),
    );
    check(Syntax::Css, ".foo { c#abc| }", Some("c#abc"));
    check(Syntax::Css, ".foo { color: | }", None);
}
