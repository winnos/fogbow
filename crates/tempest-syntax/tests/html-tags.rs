use tempest_syntax::{SyntaxState, html_tags, language_for_path};
use tempest_text::Buffer;

fn check<T>(
    marked: &str,
    query: impl FnOnce(&tempest_syntax::TreeSnapshot, &Buffer, usize) -> T,
) -> T {
    let caret = marked.find('|').unwrap();
    let buffer = Buffer::new(&marked.replacen('|', "", 1));
    let syntax = SyntaxState::new(language_for_path("test.html").unwrap(), &buffer).unwrap();
    query(&syntax.snapshot(), &buffer, caret)
}

#[test]
fn names_use_the_explicit_partner_of_nested_and_repeated_tags() {
    for (marked, expected) in [
        ("<div><d|iv></div></div>", Some([6..9, 12..15])),
        ("<div><div></div></|div>", Some([18..21, 1..4])),
        ("<DIV|></div>", Some([1..4, 7..10])),
        ("<p|>text", None),
        ("<div><s|pan></section></div>", None),
        ("<br|>", None),
        ("<!-- <div|></div> -->", None),
        ("<!-- <div|></div>", None),
        ("<div name='div|'></div>", None),
    ] {
        assert_eq!(
            check(marked, |tree, buffer, caret| html_tags::matching_names(
                tree,
                buffer,
                caret..caret
            )),
            expected,
            "{marked}"
        );
    }
}

#[test]
fn only_a_completed_unpaired_opening_tag_gets_a_close() {
    for (marked, close) in [
        ("<section>|", Some("</section>")),
        ("<MAIN id=\"a>b\">|", Some("</MAIN>")),
        ("<p>|<p>next", Some("</p>")),
        ("<div>|</DIV>", None),
        ("<div>|child</div>", None),
        ("<div><div>|</div>", None),
        ("<BR>|", None),
        ("<img />|", None),
        ("<input type=text>|", None),
        ("<widget />|", None),
        ("<!-- <section>| -->", None),
        ("<div><!-- unclosed <section>|</div>", None),
        ("<!-- <section>|", None),
        ("<script>|", Some("</script>")),
        ("<div title=\"<section>|\">", None),
        ("<div title=\">|", None),
        ("<script>let s = '<section>|';</script>", None),
        ("<style>p::after { content: '<section>|'; }</style>", None),
    ] {
        assert_eq!(
            check(marked, html_tags::after_opening_tag).as_deref(),
            close,
            "{marked}"
        );
    }
}

#[test]
fn a_partial_close_completes_the_nearest_still_open_tag_in_content() {
    for (marked, close) in [
        ("<div><span>text</|", Some("span>")),
        ("<div><span></span></|", Some("div>")),
        ("<div><span></|\n</div>", Some("span>")),
        ("<div><br></|", Some("div>")),
        ("<ul><li>one<li>two</|", Some("li>")),
        ("<div>\n  </|\n</div>", None),
        ("<div></|div>", None),
        ("<br></|", None),
        ("<!-- </| -->", None),
        ("<div><!-- </|", None),
        ("<a href=\"</|\">", None),
        ("<script>let s = '</|';</script>", None),
        ("<style>p { content: '</|'; }</style>", None),
    ] {
        assert_eq!(
            check(marked, html_tags::after_closing_slash).as_deref(),
            close,
            "{marked}"
        );
    }
}
