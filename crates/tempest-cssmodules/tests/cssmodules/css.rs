use std::path::Path;

use tempest_cssmodules::{CssModule, Dialect};

fn names(text: &str) -> Vec<String> {
    CssModule::parse(text, Dialect::Css)
        .classes()
        .iter()
        .map(|class| class.name.clone())
        .collect()
}

#[test]
fn extracts_class_tokens_with_byte_locations() {
    let text = ".a .b > .c {}";
    let module = CssModule::parse(text, Dialect::Css);
    assert_eq!(names(text), ["a", "b", "c"]);
    for (class, (token, column)) in module
        .classes()
        .iter()
        .zip([(".a", 0), (".b", 3), (".c", 8)])
    {
        let location = &class.locations[0];
        assert_eq!(&text[location.range.clone()], token);
        assert_eq!((location.line, location.column), (0, column));
    }
    for (path, dialect) in [
        ("a.module.css", Dialect::Css),
        ("sub/a.module.scss", Dialect::Scss),
        ("a.module.less", Dialect::Less),
    ] {
        assert_eq!(Dialect::from_path(Path::new(path)), Some(dialect));
    }
    assert_eq!(Dialect::from_path(Path::new("a.css")), None);
    assert_eq!(Dialect::from_path(Path::new("a.module.css.bak")), None);
}

#[test]
fn repeated_classes_keep_all_locations_in_source_order() {
    let module = CssModule::parse(".a, .b, .a {}\n.b .a {}", Dialect::Css);
    let classes = module.classes();
    assert_eq!(classes.len(), 2);
    assert_eq!(classes[0].name, "a");
    assert_eq!(classes[1].name, "b");
    assert_eq!(
        classes[0]
            .locations
            .iter()
            .map(|location| location.range.clone())
            .collect::<Vec<_>>(),
        [0..2, 8..10, 17..19]
    );
}

#[test]
fn selector_functions_contain_classes() {
    assert_eq!(
        names(".a:not(.b):is(.c,.d):where(.e .f):has(> .g) {}"),
        ["a", "b", "c", "d", "e", "f", "g"]
    );
}

#[test]
fn skips_dots_outside_selectors() {
    assert_eq!(
        names(
            r#"/* .hidden {} */ .shown[attr="a.b"] { margin: .5em; content: ".text{}"; background: url(a.b) }"#
        ),
        ["shown"]
    );
}

#[test]
fn decodes_css_escapes_without_changing_ranges() {
    let text = r".a\:b .\66 oo .caf\e9 {}";
    let module = CssModule::parse(text, Dialect::Css);
    assert_eq!(names(text), ["a:b", "foo", "café"]);
    assert_eq!(
        &text[module.classes()[0].locations[0].range.clone()],
        r".a\:b"
    );
    assert_eq!(
        &text[module.classes()[1].locations[0].range.clone()],
        r".\66 oo"
    );
}

#[test]
fn scans_group_at_rules_and_skips_non_selector_bodies() {
    assert_eq!(
        names(
            "@media (x) { .a {} } @supports (x:y) { .b {} } @container foo { .c {} } @layer bar { .d {} } @keyframes anim { 50.5% {} .bad {} } @font-face { .bad {} } @page { .bad {} }"
        ),
        ["a", "b", "c", "d"]
    );
}

#[test]
fn recovers_from_stray_brace_open_block_and_unterminated_string() {
    assert_eq!(
        names(".before {} } .open { content: \"unterminated\n; .after {}"),
        ["before", "open", "after"]
    );
}

#[test]
fn offsets_include_bom_and_crlf_and_columns_count_bytes() {
    let text = "\u{feff}.first {}\r\né .second {}";
    let module = CssModule::parse(text, Dialect::Css);
    let classes = module.classes();
    let first = &classes[0].locations[0];
    let second = &classes[1].locations[0];
    assert_eq!(
        (first.range.clone(), first.line, first.column),
        (3..9, 0, 3)
    );
    assert_eq!(&text[second.range.clone()], ".second");
    assert_eq!((second.line, second.column), (1, 3));
}

#[test]
fn recovers_later_rules_after_unclosed_delimiters() {
    let cases: [(Dialect, &str, &[&str]); 7] = [
        (Dialect::Scss, ".a { width: calc(100% - }\n.b {}", &["b"]),
        (
            Dialect::Css,
            ".a { width: calc(1 }\n.b {}\n.c { x: f() }\n.d {}",
            &["b", "c", "d"],
        ),
        (Dialect::Css, ".a:not(.x {}\n.b {}", &["b"]),
        (Dialect::Css, ".a[data-x {}\n.b {}\n.c {}", &["b", "c"]),
        (Dialect::Scss, ".a { width: calc(1; .b {} }", &["b"]),
        (
            Dialect::Css,
            ".a { background: url(image.svg } .b {}",
            &["b"],
        ),
        (
            Dialect::Css,
            ".a { background: url(data:image/svg+xml;base64,xyz) } .b {}",
            &["a", "b"],
        ),
    ];
    let mut missing = Vec::new();
    for (dialect, text, expected) in cases {
        let module = CssModule::parse(text, dialect);
        for name in expected {
            if !module.classes().iter().any(|class| class.name == *name) {
                missing.push((name, text));
            }
        }
    }
    assert!(missing.is_empty(), "missing classes: {missing:?}");
}

#[test]
fn keeps_semicolons_inside_balanced_less_mixin_parameters() {
    assert_eq!(
        CssModule::parse(
            ".m(@first; @second) { .hidden {} } .shown {}",
            Dialect::Less
        )
        .classes()
        .iter()
        .map(|class| class.name.as_str())
        .collect::<Vec<_>>(),
        ["shown"]
    );
}

#[test]
fn scans_starting_style_and_scope_as_group_rules() {
    assert_eq!(
        names("@starting-style { .enter { opacity: 0; } } @scope (.outer) { .child {} }"),
        ["enter", "child"]
    );
}

#[test]
fn nested_starting_style_and_scope_keep_the_parent_selector() {
    let module = CssModule::parse(
        ".widget { @starting-style { &-enter {} } @scope (.outer) { &-child {} } }",
        Dialect::Scss,
    );
    let names: Vec<_> = module
        .classes()
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    assert_eq!(names, ["widget", "widget-enter", "widget-child"]);
}
