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
