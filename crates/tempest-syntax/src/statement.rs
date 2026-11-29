//! Detect the semicolon convention from the current syntax tree.

use tempest_text::Buffer;
use tree_sitter::{Node, TreeCursor};

use crate::TreeSnapshot;

/// Detect the convention from the first 200 semicolon-capable statements.
pub fn uses_semicolons(tree: &TreeSnapshot, _buffer: &Buffer) -> bool {
    let mut cursor = tree.0.walk();
    let (mut count, mut explicit) = (0, 0);
    loop {
        let node = cursor.node();
        if takes_semicolon(node) && !node.has_error() && !node.is_missing() {
            count += 1;
            explicit += usize::from(semicolon(node));
            if count == 200 {
                break;
            }
        }
        if !advance(&mut cursor, true) {
            break;
        }
    }
    explicit * 2 >= count
}

fn takes_semicolon(node: Node<'_>) -> bool {
    match node.kind() {
        "lexical_declaration" | "variable_declaration" => !node.parent().is_some_and(|parent| {
            parent.kind() == "for_statement"
                || (parent.is_error() && parent.child(0).is_some_and(|first| first.kind() == "for"))
        }),
        "export_statement" => node.child_by_field_name("declaration").is_none(),
        "expression_statement"
        | "return_statement"
        | "throw_statement"
        | "break_statement"
        | "continue_statement"
        | "debugger_statement"
        | "import_statement"
        | "type_alias_declaration"
        | "do_statement" => true,
        _ => false,
    }
}

fn semicolon(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !child.is_extra())
        .last()
        .is_some_and(|last| last.kind() == ";" && !last.is_missing())
}

fn advance(cursor: &mut TreeCursor<'_>, descend: bool) -> bool {
    if descend && cursor.goto_first_child() {
        return true;
    }
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn parse(path: &str, source: &str) -> (Buffer, TreeSnapshot, &'static str) {
        let buffer = Buffer::new(source);
        let language = language_for_path(path).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        (buffer, tree, language.id)
    }

    fn semicolons(source: &str) -> bool {
        let (buffer, tree, _) = parse("example.ts", source);
        uses_semicolons(&tree, &buffer)
    }

    #[test]
    fn semicolon_style_follows_the_file() {
        assert!(semicolons("const a = 1;\nfoo();\nbar()"));
        assert!(!semicolons("const a = 1\nfoo()\nbar();"));
        assert!(!semicolons("for (let i = 0; i < n; i++) {}\nfoo()"));
    }

    #[test]
    fn a_tie_and_an_empty_file_use_semicolons() {
        assert!(semicolons(""));
        assert!(semicolons("foo();\nbar()"));
    }

    #[test]
    fn only_the_first_two_hundred_statements_are_counted() {
        let before_limit = "foo();\n".repeat(100) + &"bar()\n".repeat(100);
        assert!(semicolons(&(before_limit + &"baz()\n".repeat(101))));
    }
}
