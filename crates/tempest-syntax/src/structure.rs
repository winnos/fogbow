//! Structural queries expose byte ranges, keeping parser types out of callers.
use std::ops::Range;

use crate::TreeSnapshot;

pub fn ancestor_ranges(tree: &TreeSnapshot, range: Range<usize>) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end);
    while let Some(current) = node {
        let bytes = current.byte_range();
        if result.last() != Some(&bytes) {
            result.push(bytes);
        }
        node = current.parent();
    }
    result
}

/// A pair consists of the opener's byte and one byte past the closer.
/// Tokens in strings, comments and regex literals never become bracket pairs.
pub fn bracket_pair(tree: &TreeSnapshot, byte: usize, braces_only: bool) -> Option<Range<usize>> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if matches!(
            current.kind(),
            "string" | "template_string" | "comment" | "regex"
        ) && byte < current.end_byte()
        {
            return None;
        }
        for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
            if braces_only && open != "{" {
                continue;
            }
            let mut cursor = current.walk();
            let opener = current
                .children(&mut cursor)
                .find(|child| child.kind() == open);
            let mut cursor = current.walk();
            let closer = current
                .children(&mut cursor)
                .find(|child| child.kind() == close);
            if let (Some(opener), Some(closer)) = (opener, closer)
                && opener.start_byte() <= byte
                && byte <= closer.end_byte()
            {
                return Some(opener.start_byte()..closer.end_byte());
            }
        }
        node = current.parent();
    }
    None
}

/// True at text or a child element/expression boundary, not within attributes
/// or JavaScript embedded in an expression container.
pub fn among_jsx_children(tree: &TreeSnapshot, byte: usize) -> bool {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if matches!(current.kind(), "jsx_attribute" | "jsx_closing_element")
            || (matches!(
                current.kind(),
                "jsx_opening_element" | "jsx_self_closing_element" | "jsx_expression"
            ) && byte > current.start_byte())
        {
            return false;
        }
        let Some(parent) = current.parent() else {
            return false;
        };
        if matches!(parent.kind(), "jsx_element" | "jsx_fragment")
            && !matches!(
                current.kind(),
                "jsx_opening_element" | "jsx_closing_element"
            )
        {
            return true;
        }
        node = Some(parent);
    }
    false
}

/// Project-owned indentation kinds. Counts depend on structure, not existing
/// whitespace; a closing delimiter uses the indentation of its opener's line.
pub fn indentation_level(
    tree: &TreeSnapshot,
    buffer: &tempest_text::Buffer,
    row: usize,
    language: &str,
) -> Option<usize> {
    let line = buffer.line(row)?.to_string();
    let body = line.trim_start_matches([' ', '\t']);
    let byte = buffer.line_to_byte(row) + line.len() - body.len();
    if body.starts_with([')', ']', '}'])
        && let Some(pair) = bracket_pair(tree, byte, false)
        && pair.end - 1 == byte
    {
        let opener_row = buffer.byte_to_line(pair.start);
        if opener_row < row {
            return indentation_level(tree, buffer, opener_row, language);
        }
    }
    let kinds: &[&str] = match language {
        "json" => &["object", "array"],
        "typescript" | "tsx" => &[
            "statement_block",
            "class_body",
            "object",
            "object_pattern",
            "array",
            "array_pattern",
            "arguments",
            "formal_parameters",
            "switch_body",
            "enum_body",
            "interface_body",
            "object_type",
            "type_arguments",
            "type_parameters",
            "jsx_element",
            "jsx_fragment",
            "jsx_expression",
        ],
        "javascript" => &[
            "statement_block",
            "class_body",
            "object",
            "object_pattern",
            "array",
            "array_pattern",
            "arguments",
            "formal_parameters",
            "switch_body",
            "jsx_element",
            "jsx_fragment",
            "jsx_expression",
        ],
        _ => &[],
    };
    let mut level = 0;
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if current.kind() == "template_string"
            || (current.kind() == "comment"
                && buffer
                    .slice(current.start_byte()..current.end_byte())
                    .is_ok_and(|text| text.chunks().flat_map(str::bytes).take(2).eq([b'/', b'*'])))
        {
            return None;
        }
        if current.kind() == "jsx_closing_element"
            && body.starts_with("</")
            && let Some(element) = current.parent()
        {
            let opener_row = element.start_position().row;
            if opener_row < row {
                return indentation_level(tree, buffer, opener_row, language);
            }
        }
        if current.start_position().row < row && kinds.contains(&current.kind()) {
            level += 1;
        }
        node = current.parent();
    }
    Some(level)
}
