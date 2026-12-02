use tempest_syntax::{
    SyntaxState,
    html_tags::{self, TAG_WINDOW_BYTES},
    language_for_path,
};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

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

fn insert(buffer: &mut Buffer, at: usize, text: &str) -> tempest_text::AppliedTransaction {
    let mut selections = SelectionSet::caret(at);
    edit(buffer, &mut selections, at..at, text)
}

fn edit(
    buffer: &mut Buffer,
    selections: &mut SelectionSet,
    range: std::ops::Range<usize>,
    text: &str,
) -> tempest_text::AppliedTransaction {
    let caret = range.start + text.len();
    Transaction::new(
        vec![Change::new(range, text)],
        selections.clone(),
        SelectionSet::caret(caret),
    )
    .apply(buffer, selections)
    .unwrap()
}

fn prepared(buffer: &Buffer) -> tempest_syntax::TreeSnapshot {
    let tree = parse(buffer).snapshot();
    html_tags::prepare_tag_context(&tree, buffer);
    tree
}

fn parse(buffer: &Buffer) -> SyntaxState {
    SyntaxState::new(language_for_path("test.html").unwrap(), buffer).unwrap()
}

fn compare_windows(
    label: &str,
    original: Buffer,
    first: tempest_text::AppliedTransaction,
    mut intermediate: Buffer,
    caret: usize,
    expected: Option<&str>,
    answers: [bool; 2],
) {
    let old = prepared(&original);
    let unfinished = prepared(&intermediate);
    let last = insert(&mut intermediate, caret, ">");
    let fresh = parse(&intermediate).snapshot();
    let exact = html_tags::after_opening_tag(&fresh, &intermediate, caret + 1);
    assert_eq!(exact.as_deref(), expected, "{label}: full parse");
    let records = [first, last];
    for (label_state, context, records, answers) in [
        ("before typing", old, records.as_slice(), answers[0]),
        ("after partial input", unfinished, &records[1..], answers[1]),
    ] {
        let edits = html_tags::edited_ranges(records).unwrap();
        let nearby = html_tags::after_opening_tag_near(
            &context.edited(records),
            &intermediate,
            caret + 1,
            &edits,
            TAG_WINDOW_BYTES,
        );
        assert_eq!(
            nearby,
            answers.then(|| exact.clone()),
            "{label}: {label_state}"
        );
    }
}

#[test]
fn guarded_windows_match_the_full_open_tag_decision() {
    let siblings = "<div class='item'>item</div>\n".repeat(2_600);
    let plain = "A line of text.\n".repeat(4_300);
    for (label, left, input, right, expected, answers) in [
        (
            "1. section in a flat body",
            format!("<html><body>\n{siblings}"),
            "<section",
            format!("{siblings}</body></html>"),
            Some("</section>"),
            [true, false],
        ),
        (
            "2. steals the far parent close",
            format!("<div id=app>\n{siblings}"),
            "<div",
            format!("{siblings}</DIV>"),
            None,
            [true, false],
        ),
        (
            "3. a different far parent close",
            format!("<span>\n{siblings}"),
            "<div",
            format!("{siblings}</span>"),
            Some("</div>"),
            [true, false],
        ),
        (
            "4a. arrow in script",
            format!("<script>\n{plain}"),
            "=",
            format!("{plain}</script>"),
            None,
            [true, true],
        ),
        (
            "4b. tag in script",
            format!("<script>\n{plain}"),
            "<b",
            format!("{plain}</script>"),
            None,
            [true, true],
        ),
        (
            "4c. tag in closed comment",
            format!("<!--\n{plain}"),
            "<b",
            format!("{plain}-->"),
            None,
            [true, true],
        ),
        (
            "5. an earlier edit closes the script",
            format!("<script>\n{plain}"),
            "</script><b",
            format!("{siblings}</script>"),
            Some("</b>"),
            [false, false],
        ),
        (
            "6. far unterminated comment",
            format!("<div><!-- unclosed\n{plain}{siblings}"),
            "<section",
            format!("{siblings}</div>"),
            None,
            [true, true],
        ),
        (
            "7. missing body and html closes",
            format!("<html><body>\n{siblings}"),
            "<section",
            siblings.clone(),
            Some("</section>"),
            [true, false],
        ),
        (
            "8. restricting paragraph parent",
            format!("<p>\n{plain}"),
            "<span",
            format!("{plain}</p>"),
            Some("</span>"),
            [false, false],
        ),
        (
            "9. a stray end tag beyond the window",
            format!("<body>\n{siblings}"),
            "<section",
            format!("{siblings}</section></body>"),
            None,
            [false, false],
        ),
        (
            "9b. a nested stray end tag beyond the window",
            format!("<body>\n{siblings}"),
            "<section",
            format!("{siblings}<div></section></div></body>"),
            None,
            [false, false],
        ),
        (
            "11. line cuts in a large text child",
            format!("<main>\n{plain}"),
            "<section",
            format!("\n{plain}</main>"),
            Some("</section>"),
            [true, false],
        ),
        (
            "12. a following start tag implicitly closes the typed paragraph",
            format!("<body>\n{siblings}"),
            "<p",
            format!("{siblings}</body>"),
            Some("</p>"),
            [true, false],
        ),
    ] {
        let original = Buffer::new(&format!("{left}{right}"));
        assert!(original.len_bytes() >= 4 * TAG_WINDOW_BYTES, "{label}");
        let mut buffer = original.snapshot();
        let first = insert(&mut buffer, left.len(), input);
        let caret = left.len() + input.len();
        if label.starts_with("1.") {
            // The original partial start tag swallows the first div's start
            // and wraps the subsequent siblings in an error-bearing element.
            let syntax = parse(&buffer);
            let root = syntax.tree().root_node();
            let recovery = root
                .descendant_for_byte_range(caret - 1, caret)
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            eprintln!(
                "{label}: recovered {} (has_error={}) spans {} bytes",
                recovery.kind(),
                recovery.has_error(),
                recovery.byte_range().len(),
            );
            assert_eq!(recovery.kind(), "element");
            assert!(recovery.has_error() && recovery.byte_range().len() > TAG_WINDOW_BYTES);
        }
        compare_windows(label, original, first, buffer, caret, expected, answers);
    }
}

#[test]
fn retyping_a_delimiter_with_a_far_partner_falls_back() {
    let siblings = "<div>Some more text</div>\n".repeat(5_500);
    let original = Buffer::new(&format!("<main><section>{siblings}</section></main>"));
    let mut buffer = original.snapshot();
    let caret = "<main><section".len();
    let first = edit(
        &mut buffer,
        &mut SelectionSet::caret(caret),
        caret..caret + 1,
        "",
    );
    compare_windows(
        "10. retyped delimiter",
        original,
        first,
        buffer,
        caret,
        None,
        [false, false],
    );
}

#[test]
fn an_edit_can_enable_a_raw_text_terminator_beyond_its_neighbours() {
    let filler = "The next line.\n".repeat(4_700);
    let head = format!("<script>\n{filler}");
    let middle = format!("{}</script>const element = ", "<".repeat(13));
    let right = format!("{filler}</script>");
    let original = Buffer::new(&format!("{head}{middle}{right}"));
    let context = prepared(&original);
    let mut preview = original.snapshot();
    let first = insert(&mut preview, head.len(), "<");
    let caret = head.len() + 1 + middle.len();
    let tag = insert(&mut preview, caret, "<b");
    let last = insert(&mut preview, caret + 2, ">");
    let records = [first, tag, last];
    let ranges = html_tags::edited_ranges(&records).unwrap();
    assert_eq!(
        html_tags::after_opening_tag_near(
            &context.edited(&records),
            &preview,
            caret + 3,
            &ranges,
            TAG_WINDOW_BYTES,
        ),
        None,
    );
    let full = parse(&preview).snapshot();
    assert_eq!(
        html_tags::after_opening_tag(&full, &preview, caret + 3).as_deref(),
        Some("</b>")
    );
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
