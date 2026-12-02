use std::path::Path;
use tempest_syntax::web_symbols::{LIMIT, outline};

fn rows(path: &str, source: &str) -> Vec<(u16, String)> {
    let (symbols, truncated) = outline(Path::new(path), source);
    assert!(!truncated);
    symbols
        .into_iter()
        .map(|symbol| {
            assert!(symbol.range.contains(&symbol.selection.start));
            (symbol.depth, symbol.name)
        })
        .collect()
}

fn expected(rows: &[(u16, &str)]) -> Vec<(u16, String)> {
    rows.iter()
        .map(|&(depth, name)| (depth, name.to_owned()))
        .collect()
}

#[test]
fn stylesheets_list_rules_and_declarations_at_their_depth() {
    for extension in ["css", "scss", "less"] {
        assert_eq!(
            rows(
                &format!("theme.{extension}"),
                "@media screen { .card { --tone: red; &:hover { color: red; } } }"
            ),
            expected(&[
                (0, "@media screen"),
                (1, ".card"),
                (2, "--tone"),
                (2, "&:hover")
            ]),
            "{extension}"
        );
    }
    assert_eq!(
        rows(
            "theme.scss",
            "$tone: red; @mixin ring { .ring { color: $tone; } } @function count() { @return 1; } %base { color: red; }"
        ),
        expected(&[
            (0, "$tone"),
            (0, "@mixin ring"),
            (1, ".ring"),
            (0, "@function count"),
            (0, "%base")
        ])
    );
    assert_eq!(
        rows(
            "theme.less",
            "@tone: red; .ring() { .nested { color: @tone; } }"
        ),
        expected(&[(0, "@tone"), (0, ".ring"), (1, ".nested")])
    );
}

#[test]
fn css_at_rule_blocks_and_keyframes_are_outline_rows() {
    assert_eq!(
        rows(
            "theme.css",
            "@supports (display: grid) { @layer base { .tile {} } } @font-face { font-family: Test; } @keyframes fade { from {} to {} }"
        ),
        expected(&[
            (0, "@supports (display: grid)"),
            (1, "@layer base"),
            (2, ".tile"),
            (0, "@font-face"),
            (0, "@keyframes fade"),
            (1, "from"),
            (1, "to")
        ])
    );
}

#[test]
fn html_uses_element_tree_and_tag_id_class_labels() {
    assert_eq!(
        rows(
            "index.html",
            "<!doctype html><main class='one two' id=home><img src='a.png'><div><custom-item /></div><script></script></main>"
        ),
        expected(&[
            (0, "main#home.one.two"),
            (1, "img"),
            (1, "div"),
            (2, "custom-item"),
            (1, "script")
        ])
    );
}

#[test]
fn outline_caps_rows_without_reordering() {
    let source: String = (0..=LIMIT).map(|i| format!(".r{i} {{}}\n")).collect();
    let (symbols, truncated) = outline(Path::new("large.css"), &source);
    assert!(truncated);
    assert_eq!(symbols.len(), LIMIT);
    assert_eq!(symbols[0].name, ".r0");
    assert_eq!(symbols.last().unwrap().name, format!(".r{}", LIMIT - 1));
}
