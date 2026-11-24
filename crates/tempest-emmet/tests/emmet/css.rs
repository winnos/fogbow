use super::expand_as;
use tempest_emmet::{EmmetError, ErrorKind, Expansion, Syntax};

fn css(abbreviation: &str) -> Expansion {
    expand_as(abbreviation, Syntax::Css).unwrap()
}

#[test]
fn m10_is_margin_10px() {
    assert_eq!(css("m10").text(), "margin: 10px;");
}

#[test]
fn multiple_values_join_with_spaces() {
    assert_eq!(css("p10-5-20-0").text(), "padding: 10px 5px 20px 0px;");
}

#[test]
fn negative_values_keep_their_sign() {
    assert_eq!(css("m-10--5-20").text(), "margin: -10px -5px 20px;");
}

#[test]
fn percent_em_rem_units() {
    assert_eq!(
        css("w100p+h2e+gap3r+fz4x").text(),
        "width: 100%;\nheight: 2em;\ngap: 3rem;\nfont-size: 4ex;"
    );
}

#[test]
fn decimal_defaults_to_em() {
    assert_eq!(css("m1.5").text(), "margin: 1.5em;");
}

#[test]
fn unitless_properties_get_no_unit() {
    assert_eq!(
        css("lh1.5+op0.5+z2+fw600+fx1-0-0").text(),
        "line-height: 1.5;\nopacity: 0.5;\nz-index: 2;\nfont-weight: 600;\nflex: 1 0 0;"
    );
}

#[test]
fn auto_and_hex_colour_values() {
    assert_eq!(
        css("ma+c#f+bgc#fc0+bg#ffcc00").text(),
        "margin: auto;\ncolor: #fff;\nbackground-color: #fc0;\nbackground: #ffcc00;"
    );
}

#[test]
fn important_suffix() {
    assert_eq!(
        css("mt5!+df!").text(),
        "margin-top: 5px !important;\ndisplay: flex !important;"
    );
}

#[test]
fn keyword_shorthands_expand() {
    let cases = [
        ("df", "display: flex;"),
        ("db", "display: block;"),
        ("dib", "display: inline-block;"),
        ("dn", "display: none;"),
        ("dg", "display: grid;"),
        ("posa", "position: absolute;"),
        ("posr", "position: relative;"),
        ("posf", "position: fixed;"),
        ("poss", "position: sticky;"),
        ("tac", "text-align: center;"),
        ("tal", "text-align: left;"),
        ("tar", "text-align: right;"),
        ("fwb", "font-weight: bold;"),
        ("ovh", "overflow: hidden;"),
    ];
    for (key, declaration) in cases {
        assert_eq!(css(key).text(), declaration, "{key}");
    }
}

#[test]
fn plus_joins_declarations_on_separate_lines() {
    let expansion = css("m10+df+ta");
    assert_eq!(
        expansion.snippet(),
        "margin: 10px;\ndisplay: flex;\ntext-align: ${1};"
    );
    assert_eq!(
        expand_as("m10+", Syntax::Css).unwrap_err(),
        EmmetError {
            kind: ErrorKind::UnexpectedCharacter('+'),
            offset: 3
        }
    );
}

#[test]
fn property_without_value_gets_a_tab_stop() {
    let expansion = css("m+bgc");
    assert_eq!(
        expansion.snippet(),
        "margin: ${1};\nbackground-color: ${2};"
    );
    assert_eq!(expansion.text(), "margin: ;\nbackground-color: ;");
    assert_eq!(
        expansion.tab_stops(),
        [8, "margin: ;\nbackground-color: ".len()]
    );
}

#[test]
fn unknown_css_abbreviation_is_an_error() {
    assert_eq!(
        expand_as("m10+qqq", Syntax::Css).unwrap_err(),
        EmmetError {
            kind: ErrorKind::UnknownCssAbbreviation,
            offset: 4
        }
    );
}

#[test]
fn every_key_in_the_property_table_expands() {
    let cases = [
        ("m", "margin"),
        ("mt", "margin-top"),
        ("mr", "margin-right"),
        ("mb", "margin-bottom"),
        ("ml", "margin-left"),
        ("p", "padding"),
        ("pt", "padding-top"),
        ("pr", "padding-right"),
        ("pb", "padding-bottom"),
        ("pl", "padding-left"),
        ("w", "width"),
        ("h", "height"),
        ("maw", "max-width"),
        ("mah", "max-height"),
        ("miw", "min-width"),
        ("mih", "min-height"),
        ("t", "top"),
        ("r", "right"),
        ("b", "bottom"),
        ("l", "left"),
        ("fz", "font-size"),
        ("fw", "font-weight"),
        ("lh", "line-height"),
        ("c", "color"),
        ("bg", "background"),
        ("bgc", "background-color"),
        ("bd", "border"),
        ("bdrs", "border-radius"),
        ("op", "opacity"),
        ("z", "z-index"),
        ("d", "display"),
        ("pos", "position"),
        ("fl", "float"),
        ("ov", "overflow"),
        ("ta", "text-align"),
        ("td", "text-decoration"),
        ("gap", "gap"),
        ("fx", "flex"),
    ];
    for (key, property) in cases {
        assert_eq!(css(key).snippet(), format!("{property}: ${{1}};"), "{key}");
    }
}

#[test]
fn hex_values_require_a_property_that_accepts_colour() {
    for (abbreviation, offset) in [("m#fff", 1), ("bdrs#000", 4), ("p10-#f", 4)] {
        assert_eq!(
            expand_as(abbreviation, Syntax::Css).unwrap_err(),
            EmmetError {
                kind: ErrorKind::UnknownCssAbbreviation,
                offset,
            }
        );
    }
    assert_eq!(
        css("bd1-#abc+td#ffcc00").text(),
        "border: 1px #abc;\ntext-decoration: #ffcc00;"
    );
}
