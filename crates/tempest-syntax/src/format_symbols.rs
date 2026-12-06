//! Local Structure and breadcrumb symbols for TOML, YAML and Markdown.
use crate::web_symbols::{Kind, LIMIT, Symbol, child, parse, preorder};
use std::{ops::Range, path::Path};
use tree_sitter::Node;

pub fn outline(path: &Path, source: &str) -> (Vec<Symbol>, bool) {
    let Some(language) = crate::language_for_path(path) else {
        return (Vec::new(), false);
    };
    let id = language.id;
    if !matches!(id, "toml" | "yaml" | "markdown") {
        return (Vec::new(), false);
    }
    let Some(tree) = parse(path, source) else {
        return (Vec::new(), false);
    };
    let root = tree.root_node();
    if id == "markdown" {
        return markdown(root, source);
    }
    let multiple_documents = id == "yaml" && {
        let mut cursor = root.walk();
        root.named_children(&mut cursor)
            .filter(|node| node.kind() == "document")
            .nth(1)
            .is_some()
    };
    let mut document = 0;
    let mut symbols = Vec::new();
    let mut ancestors = Vec::new();
    let mut key_end = 0;
    for node in preorder(root) {
        if node.start_byte() < key_end {
            continue;
        }
        let row = match (id, node.kind()) {
            ("toml", "table" | "table_array_element") => toml_header(node, source),
            ("toml", "pair") => {
                let mut cursor = node.walk();
                node.named_children(&mut cursor)
                    .find(|key| matches!(key.kind(), "bare_key" | "quoted_key" | "dotted_key"))
                    .map(|key| named(source, Kind::Property, key.byte_range()))
            }
            ("yaml", "document") if multiple_documents => {
                document += 1;
                let start = node.start_byte();
                Some((format!("Document {document}"), Kind::Element, start..start))
            }
            ("yaml", "block_mapping_pair" | "flow_pair") => node
                .child_by_field_name("key")
                .filter(|key| !key.is_missing() && !key.byte_range().is_empty())
                .map(|key| {
                    key_end = key.end_byte();
                    named(source, Kind::Property, key.byte_range())
                }),
            ("yaml", "block_sequence_item") => Some(yaml_item(node, source)),
            _ => None,
        };
        let Some((name, kind, selection)) = row else {
            continue;
        };
        if symbols.len() == LIMIT {
            return (symbols, true);
        }
        while ancestors
            .last()
            .is_some_and(|end| *end <= node.start_byte())
        {
            ancestors.pop();
        }
        symbols.push(Symbol {
            name,
            kind,
            selection,
            range: node.byte_range(),
            depth: ancestors.len() as u16,
        });
        ancestors.push(node.end_byte());
    }
    (symbols, false)
}

fn named(source: &str, kind: Kind, selection: Range<usize>) -> (String, Kind, Range<usize>) {
    (source[selection.clone()].to_owned(), kind, selection)
}

fn toml_header(node: Node<'_>, source: &str) -> Option<(String, Kind, Range<usize>)> {
    let closer = if node.kind() == "table" { "]" } else { "]]" };
    let mut cursor = node.walk();
    let end = node
        .children(&mut cursor)
        .find(|child| child.kind() == closer && !child.is_missing())?
        .end_byte();
    Some(named(source, Kind::Element, node.start_byte()..end))
}

fn yaml_item(node: Node<'_>, source: &str) -> (String, Kind, Range<usize>) {
    let mut cursor = node.walk();
    let value = node
        .named_children(&mut cursor)
        .find(|child| !child.is_extra());
    if let Some(value) = value {
        if let Some(mapping) =
            child(value, "block_mapping").or_else(|| child(value, "flow_mapping"))
        {
            let mut cursor = mapping.walk();
            for pair in mapping.named_children(&mut cursor) {
                if let Some(key) = pair.child_by_field_name("key").and_then(yaml_scalar)
                    && let Some(value) = pair.child_by_field_name("value").and_then(yaml_scalar)
                    && key.end_position().row == value.end_position().row
                {
                    return named(source, Kind::Element, key.start_byte()..value.end_byte());
                }
            }
        }
        if let Some(scalar) = yaml_scalar(value)
            && scalar.start_position().row == scalar.end_position().row
        {
            return named(source, Kind::Element, scalar.byte_range());
        }
    }
    let start = node.start_byte();
    ("Item".to_owned(), Kind::Element, start..start + 1)
}

fn yaml_scalar(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|child| {
        matches!(
            child.kind(),
            "plain_scalar" | "double_quote_scalar" | "single_quote_scalar"
        )
    })
}

fn markdown(root: Node<'_>, source: &str) -> (Vec<Symbol>, bool) {
    let mut symbols: Vec<Symbol> = Vec::new();
    let mut levels = Vec::<(u8, usize)>::new();
    for node in
        preorder(root).filter(|node| matches!(node.kind(), "atx_heading" | "setext_heading"))
    {
        let mut cursor = node.walk();
        let Some((level, marker)) = node.named_children(&mut cursor).find_map(|child| {
            let level = match child.kind() {
                "atx_h1_marker" | "setext_h1_underline" => 1,
                "atx_h2_marker" | "setext_h2_underline" => 2,
                "atx_h3_marker" => 3,
                "atx_h4_marker" => 4,
                "atx_h5_marker" => 5,
                "atx_h6_marker" => 6,
                _ => return None,
            };
            Some((level, child))
        }) else {
            continue;
        };
        // Setext headings are peers of paragraphs in the block tree. The
        // heading level determines both their parent and where their scope ends.
        while levels.last().is_some_and(|&(parent, _)| parent >= level) {
            let (_, index) = levels.pop().unwrap();
            symbols[index].range.end = node.start_byte();
        }
        if symbols.len() == LIMIT {
            return (symbols, true);
        }
        let selection = node
            .child_by_field_name("heading_content")
            .unwrap_or(marker)
            .byte_range();
        let name = source[selection.clone()]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let depth = levels.len() as u16;
        levels.push((level, symbols.len()));
        symbols.push(Symbol {
            name,
            kind: Kind::Element,
            selection,
            range: node.start_byte()..source.len(),
            depth,
        });
    }
    (symbols, false)
}
