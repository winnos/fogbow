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
