//! Source ranges of whitespace-separated class tokens in static markup attributes.
use crate::{SyntaxState, language_for_path};
use std::{ops::Range, path::Path};
use tempest_text::Buffer;
use tree_sitter::Node;

pub fn supports(path: &Path) -> bool {
    language_for_path(path)
        .is_some_and(|language| matches!(language.id, "html" | "javascript" | "tsx"))
}

pub fn scan(path: &Path, buffer: &Buffer, attributes: &[&str]) -> Vec<Range<usize>> {
    let Some(language) = language_for_path(path).filter(|_| supports(path)) else {
        return Vec::new();
    };
    let Ok(syntax) = SyntaxState::new(language, buffer) else {
        return Vec::new();
    };
    let source = buffer.to_string();
    let mut ranges = Vec::new();
    let mut cursor = syntax.tree().walk();
    loop {
        let node = cursor.node();
        if let Some(range) = class_value(node, &source, attributes) {
            let value = &source[range.clone()];
            let mut offset = range.start;
            for part in value.split_inclusive(char::is_whitespace) {
                let token = part.trim_end_matches(char::is_whitespace);
                if !token.is_empty() {
                    ranges.push(offset..offset + token.len());
                }
                offset += part.len();
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ranges;
            }
        }
    }
}

fn class_value(node: Node<'_>, source: &str, attributes: &[&str]) -> Option<Range<usize>> {
    let html = match node.kind() {
        "attribute" => true,
        "jsx_attribute" => false,
        _ => return None,
    };
    let name = &source[node.named_child(0)?.byte_range()];
    if !attributes.iter().any(|attribute| {
        if html {
            name.eq_ignore_ascii_case(attribute)
        } else {
            name == *attribute
        }
    }) || node.has_error()
    {
        return None;
    }
    let mut value = node.named_child(1)?;
    if !html && value.kind() == "jsx_expression" {
        let mut cursor = value.walk();
        value = value
            .named_children(&mut cursor)
            .find(|child| child.kind() != "comment")?;
    }
    if value.kind()
        != if html {
            "quoted_attribute_value"
        } else {
            "string"
        }
    {
        return None;
    }
    // Entity and escape decoding can change where a class begins and ends.
    let mut cursor = value.walk();
    if value.named_children(&mut cursor).any(|child| {
        matches!(
            child.kind(),
            "entity" | "html_character_reference" | "escape_sequence"
        )
    }) {
        return None;
    }
    let range = value.start_byte() + 1..value.end_byte() - 1;
    let text = &source[range.clone()];
    (!["${", "{{", "{%", "<%"]
        .iter()
        .any(|marker| text.contains(marker)))
    .then_some(range)
}

/// Read literal Tailwind darkMode selector classes from JS or TS config.
/// Configuration code is never evaluated by the scanner.
pub fn dark_mode_markers(path: &Path, source: &str) -> Vec<String> {
    let Some(language) = language_for_path(path) else {
        return Vec::new();
    };
    let Ok(syntax) = SyntaxState::new(language, &Buffer::new(source)) else {
        return Vec::new();
    };
    let mut markers = Vec::new();
    let mut cursor = syntax.tree().walk();
    loop {
        let node = cursor.node();
        if node.kind() == "pair"
            && property(node, source) == Some("darkMode")
            && let Some(value) = node.child_by_field_name("value")
        {
            markers.extend(dark_selectors(node, value, source));
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return markers;
            }
        }
    }
}

fn property<'a>(pair: Node<'_>, source: &'a str) -> Option<&'a str> {
    let key = pair.child_by_field_name("key")?;
    Some(source[key.byte_range()].trim_matches(['\'', '"']))
}

fn string<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    (node.kind() == "string" && !node.has_error())
        .then(|| &source[node.start_byte() + 1..node.end_byte() - 1])
}

fn dark_selectors(pair: Node<'_>, value: Node<'_>, source: &str) -> Vec<String> {
    let (mode, selector) = if value.kind() == "array" {
        let mut cursor = value.walk();
        let mut items = value
            .named_children(&mut cursor)
            .filter(|node| node.kind() != "comment");
        (
            items.next().and_then(|node| string(node, source)),
            items.next(),
        )
    } else {
        (string(value, source), None)
    };
    if !matches!(mode, Some("class" | "selector" | "variant")) {
        return Vec::new();
    }
    if let Some(selector) = selector {
        let mut cursor = selector.walk();
        let selectors: Vec<_> = if selector.kind() == "array" {
            selector
                .named_children(&mut cursor)
                .filter_map(|node| string(node, source))
                .collect()
        } else {
            string(selector, source).into_iter().collect()
        };
        return selectors
            .into_iter()
            .flat_map(|selector| {
                selector.match_indices('.').filter_map(move |(dot, _)| {
                    let name = selector[dot + 1..]
                        .split(|ch: char| !ch.is_alphanumeric() && ch != '-' && ch != '_')
                        .next()?;
                    (!name.is_empty()).then(|| name.to_owned())
                })
            })
            .collect();
    }
    let prefix = pair.parent().and_then(|object| {
        let mut cursor = object.walk();
        object
            .named_children(&mut cursor)
            .find(|node| property(*node, source) == Some("prefix"))?
            .child_by_field_name("value")
            .and_then(|node| string(node, source))
    });
    vec![format!("{}dark", prefix.unwrap_or_default())]
}
