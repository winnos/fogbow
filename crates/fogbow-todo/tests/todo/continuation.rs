use super::{scan, texts};

#[test]
fn indented_line_comments_join_the_item() {
    let items = scan(
        "a.ts",
        "  // TODO: first  \r\n //   second\r\n  //   third\r\n",
    );
    assert_eq!(texts(&items), ["TODO: first second third"]);
    assert_eq!(
        (items[0].line, items[0].column, items[0].end_line),
        (0, 5, 2)
    );
}

#[test]
fn indented_block_comment_lines_join_the_item() {
    for source in [
        "/* TODO: one\n    two\n */",
        "/**\n * TODO: one\n *   two\n */",
    ] {
        let items = scan("a.ts", source);
        assert_eq!(texts(&items), ["TODO: one two"]);
        assert_eq!(items[0].end_line, items[0].line + 1);
    }
    let items = scan(
        "a.html",
        "<!-- TODO: one\n    two -->\n<!--      separate -->",
    );
    assert_eq!(texts(&items), ["TODO: one two"]);
}

#[test]
fn equally_indented_line_does_not_join() {
    let items = scan("a.ts", "// TODO: one\n// two\n//   cannot resume\n");
    assert_eq!(texts(&items), ["TODO: one"]);
    assert_eq!(items[0].end_line, 0);
}

#[test]
fn line_matching_a_pattern_starts_a_new_item() {
    let items = scan(
        "a.ts",
        "// TODO: one\n//   FIXME: two\n//     second detail",
    );
    assert_eq!(texts(&items), ["TODO: one", "FIXME: two second detail"]);
    assert_eq!((items[0].end_line, items[1].end_line), (0, 2));
}

#[test]
fn blank_comment_line_ends_the_item() {
    for source in [
        "// TODO: one\n//  \n//   ignored",
        "/* TODO: one\n *\n *   ignored */",
        "// TODO: one\n\n//   nonadjacent",
        "// TODO: one\nconst a = 1; //   separated",
    ] {
        let items = scan("a.ts", source);
        assert_eq!(texts(&items), ["TODO: one"]);
        assert_eq!(items[0].end_line, 0);
    }
}
