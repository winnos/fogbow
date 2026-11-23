use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, structure::ancestor_ranges};
use tempest_text::Buffer;

fn tree(source: &str) -> TreeSnapshot {
    SyntaxState::new(language_for_path("a.tsx").unwrap(), &Buffer::new(source))
        .unwrap()
        .snapshot()
}

#[test]
fn ancestor_ranges_of_an_argument_grow_to_the_program() {
    assert_eq!(
        ancestor_ranges(&tree("f(a);\n"), 2..3),
        vec![2..3, 1..4, 0..4, 0..5, 0..6]
    );
}
#[test]
fn ancestors_with_the_same_range_are_listed_once() {
    assert_eq!(ancestor_ranges(&tree("name"), 1..1), vec![0..4]);
}

#[test]
fn bracket_queries_use_the_nearest_pair_and_exclude_literal_contents() {
    let source = "function f() { g(a[0]); }";
    let snapshot = tree(source);
    let p = source.find("[0]").unwrap();
    assert_eq!(
        tempest_syntax::structure::bracket_pair(&snapshot, p, false),
        Some(p..p + 3)
    );
    let start = source.find('{').unwrap();
    assert_eq!(
        tempest_syntax::structure::bracket_pair(&snapshot, p, true),
        Some(start..source.len())
    );
    for source in ["const s = '(x)';", "const s = /([x])/;", "// (x)\n"] {
        let p = source.find('x').unwrap();
        assert!(tempest_syntax::structure::bracket_pair(&tree(source), p, false).is_none());
    }
}

#[test]
fn jsx_children_are_distinct_from_attributes_and_expression_code() {
    let source = "const v = <div title='hello'>\n  <span/>\n  text\n  {fn(value)}\n</div>;";
    let snapshot = tree(source);
    for needle in ["<span", "text", "{fn"] {
        assert!(
            tempest_syntax::structure::among_jsx_children(&snapshot, source.find(needle).unwrap()),
            "{needle}"
        );
    }
    for needle in ["title", "hello", "value"] {
        assert!(
            !tempest_syntax::structure::among_jsx_children(&snapshot, source.find(needle).unwrap()),
            "{needle}"
        );
    }
}

#[test]
fn indentation_queries_count_containers_and_skip_multiline_literals() {
    let source = "function f() {\n if (x) {\n y();\n }\n}\n";
    let buffer = Buffer::new(source);
    let snapshot = tree(source);
    let levels: Vec<_> = (0..5)
        .map(|row| {
            tempest_syntax::structure::indentation_level(&snapshot, &buffer, row, "typescript")
        })
        .collect();
    assert_eq!(levels, vec![Some(0), Some(1), Some(2), Some(1), Some(0)]);
    for source in ["const s = `hello\n   world\n`;", "/* hello\n   world\n*/"] {
        assert_eq!(
            tempest_syntax::structure::indentation_level(
                &tree(source),
                &Buffer::new(source),
                1,
                "typescript"
            ),
            None
        );
    }
}
