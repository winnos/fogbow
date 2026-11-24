use super::html;
use tempest_emmet::{Options, Syntax, expand};

#[test]
fn ul_li_item_times_three_expands_to_indented_markup() {
    let options = Options {
        syntax: Syntax::Html,
        indent: "\t",
    };
    let expansion = expand("ul>li.item*3", &options).unwrap();
    assert_eq!(
        expansion.snippet(),
        "<ul>\n\t<li class=\"item\">${1}</li>\n\t<li class=\"item\">${2}</li>\n\t<li class=\"item\">${3}</li>\n</ul>"
    );
}

#[test]
fn tr_row_dollar_times_three_numbers_row1_to_row3() {
    assert_eq!(
        html("tr.row$*3").text(),
        "<tr class=\"row1\"></tr>\n<tr class=\"row2\"></tr>\n<tr class=\"row3\"></tr>"
    );
}

#[test]
fn double_dollar_zero_pads() {
    assert_eq!(
        html("p.item$$*3").text(),
        "<p class=\"item01\"></p>\n<p class=\"item02\"></p>\n<p class=\"item03\"></p>"
    );
}

#[test]
fn three_dollars_pad_to_three_digits() {
    assert_eq!(
        html("p.item$$$*3").text(),
        "<p class=\"item001\"></p>\n<p class=\"item002\"></p>\n<p class=\"item003\"></p>"
    );
}

#[test]
fn dollar_at_minus_counts_down() {
    assert_eq!(
        html("p.row$@-*3").text(),
        "<p class=\"row3\"></p>\n<p class=\"row2\"></p>\n<p class=\"row1\"></p>"
    );
    assert_eq!(
        html("p.row$@-5*3").text(),
        "<p class=\"row7\"></p>\n<p class=\"row6\"></p>\n<p class=\"row5\"></p>"
    );
}

#[test]
fn dollar_at_n_starts_from_n() {
    assert_eq!(
        html("h$@3#title$$@3[data-index=$@3]{Heading $@3}*2").text(),
        "<h3 id=\"title03\" data-index=\"3\">Heading 3</h3>\n<h4 id=\"title04\" data-index=\"4\">Heading 4</h4>"
    );
    assert_eq!(html("div.id$").text(), "<div class=\"id1\"></div>");
}

#[test]
fn implicit_tag_is_div_li_tr_td_option_or_span_by_parent() {
    let cases = [
        (".note", "<div class=\"note\"></div>"),
        ("ul>.note", "<ul>\n  <li class=\"note\"></li>\n</ul>"),
        ("ol>.note", "<ol>\n  <li class=\"note\"></li>\n</ol>"),
        (
            "table>.note",
            "<table>\n  <tr class=\"note\"></tr>\n</table>",
        ),
        (
            "tbody>.note",
            "<tbody>\n  <tr class=\"note\"></tr>\n</tbody>",
        ),
        (
            "thead>.note",
            "<thead>\n  <tr class=\"note\"></tr>\n</thead>",
        ),
        (
            "tfoot>.note",
            "<tfoot>\n  <tr class=\"note\"></tr>\n</tfoot>",
        ),
        ("tr>.note", "<tr>\n  <td class=\"note\"></td>\n</tr>"),
        (
            "select>.note",
            "<select>\n  <option value=\"\" class=\"note\"></option>\n</select>",
        ),
        (
            "optgroup>.note",
            "<optgroup>\n  <option value=\"\" class=\"note\"></option>\n</optgroup>",
        ),
        ("span>.note", "<span><span class=\"note\"></span></span>"),
    ];
    for (abbreviation, text) in cases {
        assert_eq!(html(abbreviation).text(), text, "{abbreviation}");
    }
}

#[test]
fn id_and_classes_combine_on_one_element() {
    assert_eq!(
        html("div#main.primary.secondary").text(),
        "<div id=\"main\" class=\"primary secondary\"></div>"
    );
}

#[test]
fn default_attributes_get_tab_stops_in_order() {
    let expansion = html("a+img+link+input+label+form+script+iframe+option");
    assert_eq!(
        expansion.snippet(),
        concat!(
            r#"<a href="${1}">${2}</a>"#,
            "\n",
            r#"<img src="${3}" alt="${4}">"#,
            "\n",
            r#"<link rel="stylesheet" href="${5}">"#,
            "\n",
            r#"<input type="text">"#,
            "\n",
            r#"<label for="${6}">${7}</label>"#,
            "\n",
            r#"<form action="${8}">${9}</form>"#,
            "\n",
            r#"<script src="${10}">${11}</script>"#,
            "\n",
            r#"<iframe src="${12}">${13}</iframe>"#,
            "\n",
            r#"<option value="${14}">${15}</option>"#,
        )
    );
    assert_eq!(expansion.tab_stops().len(), 15);
    assert_eq!(&expansion.tab_stops()[..2], &[9, 11]);
    assert_eq!(html("p{é}+a").tab_stops()[0], "<p>é</p>\n<a href=\"".len());
}

#[test]
fn void_elements_have_no_closing_tag() {
    assert_eq!(
        html("br+hr+img+input+link+meta+area+base+col+embed+source+track+wbr").text(),
        "<br>\n<hr>\n<img src=\"\" alt=\"\">\n<input type=\"text\">\n<link rel=\"stylesheet\" href=\"\">\n<meta>\n<area>\n<base>\n<col>\n<embed>\n<source>\n<track>\n<wbr>"
    );
    assert_eq!(html("br").tab_stops(), []);
}

#[test]
fn class_and_for_are_unchanged_in_html() {
    assert_eq!(
        html("label.title[for=field]").snippet(),
        r#"<label for="field" class="title">${1}</label>"#
    );
}

#[test]
fn inline_children_stay_on_one_line() {
    assert_eq!(
        html("p>{Read }+(em{this}+b{ now})+{.}").text(),
        "<p>Read <em>this</em><b> now</b>.</p>"
    );
    assert_eq!(
        html("div>span{Intro}+p{Details}+{End}").text(),
        "<div>\n  <span>Intro</span>\n  <p>Details</p>\n  End\n</div>"
    );
}

#[test]
fn dollar_brace_and_backslash_in_text_are_escaped_in_the_snippet() {
    let expansion = html(r"p{price \$5 {sum} at \path}+div");
    assert_eq!(
        expansion.snippet(),
        concat!(r"<p>price \$5 {sum\} at \\path</p>", "\n<div>${1}</div>")
    );
    assert_eq!(
        expansion.text(),
        "<p>price $5 {sum} at \\path</p>\n<div></div>"
    );
    assert_eq!(
        expansion.tab_stops(),
        ["<p>price $5 {sum} at \\path</p>\n<div>".len()]
    );
}
