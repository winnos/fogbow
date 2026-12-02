//! Syntax boundaries for Surround With in JavaScript and TypeScript.
use std::ops::Range;
use tree_sitter::Node;

use crate::parse::TreeSnapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{language_for_path, parse::SyntaxState};
    use tempest_text::Buffer;

    fn check(
        source: &str,
        selected: &str,
        file: &str,
        test: impl FnOnce(&TreeSnapshot, Range<usize>),
    ) {
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path(file).unwrap(), &buffer).unwrap();
        let start = source.find(selected).unwrap();
        test(&tree.snapshot(), start..start + selected.len());
    }

    #[test]
    fn namespace_and_namespace_export_names_cannot_take_expression_wrappers() {
        for (source, name) in [
            ("namespace Ns { export const x=1; }", "Ns"),
            ("export * as ns from './m';", "ns"),
            ("export as namespace /* UMD */ Library;", "Library"),
        ] {
            check(source, name, "sample.ts", |tree, range| {
                assert!(!complete_expression(tree, range), "{source}");
            });
        }
    }

    #[test]
    fn jsx_children_and_exact_elements_and_fragments_can_be_wrapped() {
        for (source, selected) in [
            (
                "const x = <section>hello <b />{name}</section>;",
                "lo <b />{name}",
            ),
            ("const x = <section />;", "<section />"),
            ("const x = <><b /></>;", "<><b /></>"),
        ] {
            for file in ["sample.tsx", "sample.jsx"] {
                check(source, selected, file, |tree, range| {
                    assert!(jsx_wrappable(tree, range))
                });
            }
        }
    }

    #[test]
    fn non_jsx_and_partial_child_tags_cannot_be_wrapped_as_elements() {
        for (source, selected) in [
            ("const x = ordinary;", "ordinary"),
            ("const x = <section><b /></section>;", "b /"),
            ("const x = <section a=\"name\" />;", "name"),
        ] {
            check(source, selected, "sample.tsx", |tree, range| {
                assert!(!jsx_wrappable(tree, range));
            });
        }
    }

    #[test]
    fn jsx_text_cannot_take_an_expression_wrapper() {
        check(
            "const x = <section><b />{name}</section>;",
            "<b />",
            "sample.tsx",
            |tree, range| assert!(!expression_position(tree, range)),
        );
        check(
            "const x = <section>{name}</section>;",
            "name",
            "sample.tsx",
            |tree, range| assert!(expression_position(tree, range)),
        );
        check(
            "const x = <section />;",
            "<section />",
            "sample.tsx",
            |tree, range| assert!(expression_position(tree, range)),
        );
    }

    #[test]
    fn statement_lists_reject_part_of_a_multiline_expression() {
        check(
            "call(\n  value,\n  other\n);",
            "value,",
            "sample.ts",
            |tree, range| {
                assert!(!statements(tree, range, true));
            },
        );
    }

    #[test]
    fn statement_lists_reject_jsx_children_and_module_items_inside_a_block() {
        check(
            "const x = <section>hello</section>;",
            "hello",
            "sample.tsx",
            |tree, range| {
                assert!(!statements(tree, range, false));
            },
        );
        let import = "import { value } from \"./value\";";
        check(import, import, "sample.ts", |tree, range| {
            assert!(!statements(tree, range.clone(), true));
            assert!(statements(tree, range, false));
        });
    }

    #[test]
    fn complete_statements_in_blocks_and_switch_cases_can_be_wrapped() {
        for source in [
            "function f() {\n  first();\n  second();\n}",
            "switch (i) { case 1:\n  first();\n  second();\n}",
        ] {
            check(
                source,
                "first();\n  second();",
                "sample.ts",
                |tree, range| {
                    assert!(statements(tree, range, true));
                },
            );
        }
    }
}

/// A trimmed range must cover complete sibling statements in one list.
/// Region comments may surround module-level items without moving them into a block.
pub fn statements(tree: &TreeSnapshot, range: Range<usize>, block: bool) -> bool {
    if range.is_empty() {
        return false;
    }
    let root = tree.0.root_node();
    let mut node = root.named_descendant_for_byte_range(range.start, range.start + 1);
    while let Some(first) = node {
        let Some(list) = first.parent() else { break };
        node = Some(list);
        if first.start_byte() != range.start {
            break;
        }
        if !matches!(
            list.kind(),
            "program" | "statement_block" | "switch_case" | "switch_default"
        ) {
            continue;
        }
        if matches!(list.kind(), "switch_case" | "switch_default") {
            let mut cursor = list.walk();
            let colon = list.children(&mut cursor).find(|child| child.kind() == ":");
            if colon.is_none_or(|colon| first.start_byte() < colon.end_byte()) {
                return false;
            }
        }
        let mut item = first;
        loop {
            if item.has_error()
                || matches!(item.kind(), "hash_bang_line" | "ERROR")
                || (block
                    && matches!(
                        item.kind(),
                        "import_statement"
                            | "import_alias"
                            | "export_statement"
                            | "ambient_declaration"
                            | "internal_module"
                            | "module"
                    ))
            {
                return false;
            }
            if item.end_byte() >= range.end {
                return item.end_byte() == range.end;
            }
            let Some(next) = item.next_named_sibling() else {
                return false;
            };
            item = next;
        }
    }
    false
}

pub fn jsx_wrappable(tree: &TreeSnapshot, range: Range<usize>) -> bool {
    if range.is_empty() {
        return false;
    }
    let Some(node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
    else {
        return false;
    };
    if is_jsx_element(node) && node.byte_range() == range && !node.has_error() {
        return true;
    }
    let Some(parent) = jsx_children_container(node, &range) else {
        return false;
    };
    [range.start, range.end].into_iter().all(|byte| {
        parent
            .named_descendant_for_byte_range(byte, byte + 1)
            .and_then(|node| direct_child(node, parent))
            .is_none_or(|child| child.start_byte() == byte || child.kind() == "jsx_text")
    })
}

/// A selection must be one complete expression in a position that accepts a wrapper.
pub fn complete_expression(tree: &TreeSnapshot, range: Range<usize>) -> bool {
    if range.is_empty() || !expression_position(tree, range.clone()) {
        return false;
    }
    let Some(first) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
    else {
        return false;
    };
    std::iter::successors(Some(first), Node::parent)
        .take_while(|node| node.byte_range() == range)
        .any(|node| !node.has_error() && value_expression(node))
}

fn value_expression(node: Node<'_>) -> bool {
    if !matches!(
        node.kind(),
        "array"
            | "arrow_function"
            | "as_expression"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "await_expression"
            | "binary_expression"
            | "call_expression"
            | "class"
            | "false"
            | "function_expression"
            | "generator_function"
            | "identifier"
            | "instantiation_expression"
            | "jsx_element"
            | "jsx_self_closing_element"
            | "member_expression"
            | "meta_property"
            | "new_expression"
            | "non_null_expression"
            | "null"
            | "number"
            | "object"
            | "parenthesized_expression"
            | "regex"
            | "satisfies_expression"
            | "sequence_expression"
            | "string"
            | "subscript_expression"
            | "template_string"
            | "ternary_expression"
            | "this"
            | "true"
            | "type_assertion"
            | "unary_expression"
            | "undefined"
            | "update_expression"
            | "yield_expression"
    ) {
        return false;
    }
    if crate::scope::is_binding_name(node)
        || std::iter::successors(node.parent(), Node::parent).any(|parent| {
            matches!(
                parent.kind(),
                "literal_type"
                    | "nested_type_identifier"
                    | "type_annotation"
                    | "type_arguments"
                    | "type_parameters"
                    | "type_query"
                    | "namespace_export"
            ) || (matches!(parent.kind(), "internal_module" | "module")
                && parent.child_by_field_name("name").is_some_and(|name| {
                    name.start_byte() <= node.start_byte() && node.end_byte() <= name.end_byte()
                }))
        })
    {
        return false;
    }
    let mut child = node;
    while let Some(parent) = child.parent() {
        let field = |name| parent.child_by_field_name(name) == Some(child);
        match parent.kind() {
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement"
                if field("left") =>
            {
                return false;
            }
            "update_expression" | "member_expression" if field("argument") || field("property") => {
                return false;
            }
            "if_statement" | "while_statement" | "do_statement" | "switch_statement"
            | "with_statement"
                if child == node
                    && child.kind() == "parenthesized_expression"
                    && (field("condition") || field("value") || field("object")) =>
            {
                return false;
            }
            "pair" if field("key") => return false,
            "method_definition"
            | "method_signature"
            | "abstract_method_signature"
            | "public_field_definition"
            | "field_definition"
            | "enum_assignment"
                if field("name") || field("property") =>
            {
                return false;
            }
            "import_statement" | "export_specifier" | "array_pattern" | "object_pattern"
            | "rest_pattern" => {
                return false;
            }
            "export_statement"
                if field("source")
                    || parent
                        .children(&mut parent.walk())
                        .any(|token| token.kind() == "namespace") =>
            {
                return false;
            }
            "parenthesized_expression" | "as_expression" | "non_null_expression" => child = parent,
            _ => break,
        }
    }
    true
}

/// Parentheses and template interpolation in raw JSX would become text.
pub fn expression_position(tree: &TreeSnapshot, range: Range<usize>) -> bool {
    let Some(mut node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
    else {
        return false;
    };
    let mut full_element = is_jsx_element(node) && node.byte_range() == range;
    loop {
        if matches!(
            node.kind(),
            "jsx_opening_element" | "jsx_closing_element" | "jsx_attribute"
        ) || (!full_element && is_jsx_element(node))
        {
            return false;
        }
        if node.kind() == "jsx_expression" {
            // Expressions inside braces are JavaScript. The braces themselves are JSX.
            return node.start_byte() < range.start && range.end < node.end_byte();
        }
        let Some(parent) = node.parent() else {
            return true;
        };
        node = parent;
        full_element = false;
    }
}

/// Indenting continuation bytes of a string or JSX text would change its value.
pub fn can_indent_line(tree: &TreeSnapshot, byte: usize) -> bool {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte + 1);
    while let Some(current) = node {
        if current.start_byte() < byte
            && matches!(
                current.kind(),
                "string" | "string_fragment" | "template_string" | "jsx_text" | "comment"
            )
        {
            return false;
        }
        node = current.parent();
    }
    true
}

fn is_jsx_element(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "jsx_element" | "jsx_self_closing_element" | "jsx_fragment"
    )
}

fn jsx_children_container<'tree>(
    mut node: Node<'tree>,
    range: &Range<usize>,
) -> Option<Node<'tree>> {
    loop {
        if let (Some(open), Some(close)) = (
            node.child_by_field_name("open_tag"),
            node.child_by_field_name("close_tag"),
        ) && !open.is_missing()
            && !close.is_missing()
            && open.end_byte() <= range.start
            && range.end <= close.start_byte()
        {
            return Some(node);
        }
        node = node.parent()?;
    }
}

fn direct_child<'tree>(mut node: Node<'tree>, parent: Node<'tree>) -> Option<Node<'tree>> {
    loop {
        let outer = node.parent()?;
        if outer == parent {
            return Some(node);
        }
        node = outer;
    }
}
