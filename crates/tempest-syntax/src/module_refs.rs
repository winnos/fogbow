//! Literal JS/TS module specifiers with source ranges.
use std::ops::Range;

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::TreeSnapshot;

pub fn specifiers(tree: &TreeSnapshot, buffer: &Buffer) -> Vec<(Range<usize>, String)> {
    let root = tree.0.root_node();
    let mut cursor = root.walk();
    let mut result = Vec::new();
    loop {
        let node = cursor.node();
        let source = match node.kind() {
            "import_statement" | "export_statement" | "import_require_clause" => {
                node.child_by_field_name("source")
            }
            "call_expression" if is_module_call(node, buffer) => {
                node.child_by_field_name("arguments").and_then(|args| {
                    args.named_children(&mut args.walk())
                        .find(|arg| !arg.is_extra())
                })
            }
            _ => None,
        };
        if let Some(source) = source
            && let Some(value) = literal(source, buffer)
        {
            result.push((source.byte_range(), value));
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return result;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

fn is_module_call(node: Node<'_>, buffer: &Buffer) -> bool {
    node.child_by_field_name("function")
        .is_some_and(|function| {
            function.kind() == "import"
                || (function.kind() == "identifier"
                    && buffer
                        .slice(function.byte_range())
                        .is_ok_and(|name| name.to_string() == "require"))
        })
}

fn literal(node: Node<'_>, buffer: &Buffer) -> Option<String> {
    if !matches!(node.kind(), "string" | "template_string")
        || node
            .named_children(&mut node.walk())
            .any(|child| child.kind() == "template_substitution")
    {
        return None;
    }
    let range = node.start_byte() + 1..node.end_byte().checked_sub(1)?;
    let text = buffer.slice(range).ok()?.to_string();
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    #[test]
    fn finds_static_imports_reexports_require_and_dynamic_import() {
        let source = "import type { A } from './a';\nimport './init';\nexport { B } from './b';\nexport * from './c';\nconst d = require('./d');\nvoid import('./e');\nimport F = require('./f');\nconst ignored = './string';\nobj.require('./method');";
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path("main.ts").unwrap(), &buffer).unwrap();
        let specifiers = specifiers(&syntax.snapshot(), &buffer);
        assert_eq!(
            specifiers
                .iter()
                .map(|(_, specifier)| specifier.as_str())
                .collect::<Vec<_>>(),
            ["./a", "./init", "./b", "./c", "./d", "./e", "./f"]
        );
        for (range, specifier) in specifiers {
            assert_eq!(&source[range], format!("'{specifier}'"));
        }
    }
}
