use std::{ops::Range, path::Path};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{SyntaxState, TreeSnapshot, is_json_family, language_for_path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageKind {
    Read,
    Write,
    Import,
}

/// Classify an identifier at a byte range in the buffer that this tree parsed.
pub fn usage_kind(tree: &TreeSnapshot, range: Range<usize>) -> Option<UsageKind> {
    let root = tree.0.root_node();
    if range.start > range.end || range.end > root.end_byte() {
        return None;
    }
    let node = root.named_descendant_for_byte_range(range.start, range.end)?;
    if range.start >= node.end_byte()
        || !matches!(
            node.kind(),
            "identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
                | "type_identifier"
        )
    {
        return None;
    }
    let kind = if is_import(node) {
        UsageKind::Import
    } else if is_write(node) {
        UsageKind::Write
    } else {
        UsageKind::Read
    };
    Some(kind)
}

/// Parse a file once and classify all ranges in input order.
pub fn usage_kinds(
    path: &Path,
    buffer: &Buffer,
    ranges: &[Range<usize>],
) -> Vec<Option<UsageKind>> {
    let syntax = language_for_path(path)
        .filter(|language| !is_json_family(language.id))
        .and_then(|language| SyntaxState::new(language, buffer).ok());
    let Some(syntax) = syntax else {
        return vec![None; ranges.len()];
    };
    let tree = syntax.snapshot();
    ranges
        .iter()
        .map(|range| usage_kind(&tree, range.clone()))
        .collect()
}

fn is_import(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "import_statement" | "import_clause" | "import_specifier" | "namespace_import" => {
                return true;
            }
            "export_specifier" => {
                return parent
                    .parent()
                    .and_then(|clause| clause.parent())
                    .is_some_and(|statement| {
                        statement.kind() == "export_statement"
                            && statement.child_by_field_name("source").is_some()
                    });
            }
            _ => {}
        }
        node = parent;
    }
    false
}

fn is_write(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        let is_child = |field| parent.child_by_field_name(field) == Some(node);
        // Follow only the target through a member expression or a destructuring
        // pattern. Receivers, property keys and default values are reads.
        match parent.kind() {
            "member_expression" if is_child("property") => {}
            "array_pattern" | "object_pattern" | "rest_pattern" => {}
            "pair_pattern" if is_child("value") => {}
            "assignment_pattern" | "object_assignment_pattern" if is_child("left") => {}
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                return is_child("left");
            }
            "update_expression" => return is_child("argument"),
            "variable_declarator" => {
                return is_child("name") && parent.child_by_field_name("value").is_some();
            }
            _ => return false,
        }
        node = parent;
    }
    false
}
