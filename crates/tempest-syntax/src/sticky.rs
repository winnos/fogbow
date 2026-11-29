//! Enclosing header positions from the published parse tree.

use crate::TreeSnapshot;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub header: usize,
    /// Exclusive end byte of the scope.
    pub end: usize,
}

/// Return enclosing multiline scopes from the outermost to the innermost.
pub fn scopes_at(tree: &TreeSnapshot, language: &str, byte: usize) -> Vec<Scope> {
    let json = crate::is_json_family(language);
    if !json && !matches!(language, "javascript" | "typescript" | "tsx") {
        return Vec::new();
    }
    let root = tree.0.root_node();
    if byte >= root.end_byte() {
        return Vec::new();
    }
    let mut scopes = Vec::new();
    let mut current = root.named_descendant_for_byte_range(byte, byte + 1);
    while let Some(node) = current {
        current = node.parent();
        let header = if json {
            (node.kind() == "pair"
                && node
                    .child_by_field_name("value")
                    .is_some_and(|value| matches!(value.kind(), "object" | "array")))
            .then_some(node)
        } else {
            script_header(node)
        };
        if let Some(header) = header {
            let start = header.start_position();
            if node.end_position().row > start.row {
                scopes.push(Scope {
                    header: header.start_byte() - start.column,
                    end: node.end_byte(),
                });
            }
        }
    }
    scopes.reverse();
    scopes
}

fn script_header(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "internal_module"
        | "module"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_definition"
        | "if_statement"
        | "else_clause"
        | "for_statement"
        | "for_in_statement"
        | "while_statement"
        | "do_statement"
        | "switch_statement"
        | "try_statement"
        | "catch_clause"
        | "finally_clause" => Some(node),
        "arrow_function" | "function_expression" | "generator_function" | "object" => {
            let parent = node.parent()?;
            let field = match parent.kind() {
                "variable_declarator" | "pair" | "public_field_definition" | "field_definition" => {
                    "value"
                }
                "assignment_expression" => "right",
                _ => return None,
            };
            (parent.child_by_field_name(field) == Some(node)).then_some(parent)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use tempest_text::Buffer;

    fn scopes(path: &str, source: &str, inside: &str) -> Vec<Scope> {
        let language = language_for_path(path).unwrap();
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        scopes_at(
            &syntax.snapshot(),
            language.id,
            source.find(inside).unwrap(),
        )
    }

    #[test]
    fn scopes_at_lists_class_method_and_if_outermost_first() {
        let source = "class Receiver {\n  read() {\n    if (ready) {\n      take();\n    }\n  }\n}";
        let stack = scopes("receiver.ts", source, "take");
        assert_eq!(
            stack.iter().map(|scope| scope.header).collect::<Vec<_>>(),
            [
                0,
                source.find("  read").unwrap(),
                source.find("    if").unwrap()
            ]
        );
        assert!(stack.windows(2).all(|pair| pair[0].end > pair[1].end));
    }

    #[test]
    fn single_line_scopes_are_skipped() {
        assert!(scopes("receiver.js", "function read() { take(); }\n", "take").is_empty());
    }

    #[test]
    fn named_arrow_functions_and_object_literals_are_scopes() {
        let source = "const receiver = {\n  read: () => {\n    take();\n  },\n};";
        for path in ["receiver.js", "receiver.ts", "receiver.tsx"] {
            let stack = scopes(path, source, "take");
            assert_eq!(stack.len(), 2, "{path}");
            assert_eq!(stack[0].header, 0);
            assert_eq!(stack[1].header, source.find("  read").unwrap());
        }
        let anonymous = "listen(() => {\n  take();\n});";
        assert!(scopes("receiver.js", anonymous, "take").is_empty());
    }

    #[test]
    fn json_members_are_scopes() {
        let source = "{\n  \"receiver\": {\n    \"channels\": [\n      123\n    ]\n  }\n}";
        for path in ["receiver.json", "receiver.jsonc", "receiver.json5"] {
            let stack = scopes(path, source, "123");
            assert_eq!(stack.len(), 2, "{path}");
            assert_eq!(stack[0].header, source.find("  \"receiver").unwrap());
            assert_eq!(stack[1].header, source.find("    \"channels").unwrap());
        }
    }
}
