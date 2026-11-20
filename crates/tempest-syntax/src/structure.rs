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
