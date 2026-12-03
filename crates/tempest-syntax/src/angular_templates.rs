//! Source coordinates for Angular component metadata in a TypeScript tree.

use crate::{TreeSnapshot, web_symbols::preorder};
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

fn named(node: Node<'_>, buffer: &Buffer, name: &str) -> bool {
    buffer
        .slice(node.byte_range())
        .is_ok_and(|text| text.chunks().flat_map(str::bytes).eq(name.bytes()))
}

fn component_metadata<'tree>(decorator: Node<'tree>, buffer: &Buffer) -> Option<Node<'tree>> {
    let call = decorator.named_child(0)?;
    if decorator.kind() != "decorator"
        || call.kind() != "call_expression"
        || !named(call.child_by_field_name("function")?, buffer, "Component")
    {
        return None;
    }
    call.child_by_field_name("arguments")?
        .named_child(0)
        .filter(|node| node.kind() == "object")
}

fn property<'tree>(pair: Node<'tree>, buffer: &Buffer, name: &str) -> Option<Node<'tree>> {
    if pair.kind() != "pair" {
        return None;
    }
    let key = pair.child_by_field_name("key")?;
    let exact = named(key, buffer, name)
        || literal(key).is_some_and(|range| {
            buffer
                .slice(range)
                .is_ok_and(|text| text.chunks().flat_map(str::bytes).eq(name.bytes()))
        });
    exact.then(|| pair.child_by_field_name("value")).flatten()
}

fn literal(node: Node<'_>) -> Option<Range<usize>> {
    if !matches!(node.kind(), "string" | "template_string") || node.has_error() {
        return None;
    }
    let mut cursor = node.walk();
    if node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "template_substitution")
    {
        return None;
    }
    Some(node.start_byte() + 1..node.end_byte() - 1)
}

pub fn ranges(tree: &TreeSnapshot, buffer: &Buffer) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for decorator in preorder(tree.0.root_node()).filter(|node| node.kind() == "decorator") {
        if let Some(metadata) = component_metadata(decorator, buffer) {
            let mut cursor = metadata.walk();
            ranges.extend(
                metadata
                    .named_children(&mut cursor)
                    .filter_map(|pair| literal(property(pair, buffer, "template")?)),
            );
        }
    }
    ranges
}

fn metadata_at<'tree>(
    tree: &'tree TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Option<Node<'tree>> {
    let root = tree.0.root_node();
    let mut node = root.descendant_for_byte_range(byte, byte)?;
    loop {
        if node.kind() == "decorator" {
            return component_metadata(node, buffer);
        }
        node = node.parent()?;
    }
}

fn includes(node: Node<'_>, byte: usize) -> bool {
    literal(node).is_some_and(|range| range.start <= byte && byte <= range.end)
}

pub fn contains(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> bool {
    let Some(metadata) = metadata_at(tree, buffer, byte) else {
        return false;
    };
    let mut cursor = metadata.walk();
    metadata
        .named_children(&mut cursor)
        .any(|pair| property(pair, buffer, "template").is_some_and(|value| includes(value, byte)))
}

pub fn resource_at(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> bool {
    let Some(metadata) = metadata_at(tree, buffer, byte) else {
        return false;
    };
    let mut cursor = metadata.walk();
    metadata.named_children(&mut cursor).any(|pair| {
        property(pair, buffer, "templateUrl").is_some_and(|value| includes(value, byte))
            || property(pair, buffer, "styleUrls").is_some_and(|value| {
                if value.kind() != "array" {
                    return false;
                }
                let mut cursor = value.walk();
                value
                    .named_children(&mut cursor)
                    .any(|node| includes(node, byte))
            })
    })
}
