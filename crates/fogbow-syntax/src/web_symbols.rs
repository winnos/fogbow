//! Tree-sitter outline for stylesheets and HTML.
use std::{ops::Range, path::Path};
use tree_sitter::{Node, Parser, Tree};

pub const LIMIT: usize = 50_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Rule,
    AtRule,
    Property,
    Variable,
    Mixin,
    Function,
    Element,
    Struct,
    Enum,
    Trait,
    Impl,
    Module,
    Constant,
    Method,
}

#[derive(Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    pub range: Range<usize>,
    pub selection: Range<usize>,
    pub depth: u16,
}

pub fn supports(path: &Path) -> bool {
    crate::language_for_path(path)
        .is_some_and(|lang| matches!(lang.id, "css" | "scss" | "less" | "html"))
}

pub fn outline(path: &Path, source: &str) -> (Vec<Symbol>, bool) {
    let Some(tree) = parse(path, source) else {
        return (Vec::new(), false);
    };
    let html = crate::language_for_path(path).is_some_and(|lang| lang.id == "html");
    outline_tree(tree.root_node(), source, html, &(0..source.len()), LIMIT)
}

pub(crate) fn outline_tree(
    root: Node<'_>,
    source: &str,
    html: bool,
    within: &Range<usize>,
    limit: usize,
) -> (Vec<Symbol>, bool) {
    let mut symbols = Vec::new();
    let mut ancestors = Vec::new();
    for node in preorder(root)
        .filter(|node| within.start <= node.start_byte() && node.end_byte() <= within.end)
    {
        let row = if html {
            element(node, source)
        } else {
            stylesheet_row(node, source)
        };
        let Some((name, kind, selection)) = row else {
            continue;
        };
        if symbols.len() == limit {
            return (symbols, true);
        }
        while ancestors
            .last()
            .is_some_and(|&end| end <= node.start_byte())
        {
            ancestors.pop();
        }
        symbols.push(Symbol {
            name,
            kind,
            range: node.byte_range(),
            selection,
            depth: ancestors.len() as u16,
        });
        ancestors.push(node.end_byte());
    }
    (symbols, false)
}

fn stylesheet_row(node: Node<'_>, source: &str) -> Option<(String, Kind, Range<usize>)> {
    let first = node.named_child(0)?;
    let (kind, selection) = match node.kind() {
        "rule_set" | "keyframe_block" => (Kind::Rule, first.byte_range()),
        "mixin_definition" => (Kind::Mixin, crate::css_index::less_mixin(node, source)?),
        "mixin_statement" if child(node, "block").is_some() => {
            (Kind::Mixin, node.child_by_field_name("name")?.byte_range())
        }
        "function_statement" => (
            Kind::Function,
            node.child_by_field_name("name")?.byte_range(),
        ),
        "declaration" => {
            let name = &source[first.byte_range()];
            let kind = if name.starts_with("--") {
                Kind::Property
            } else if name.starts_with(['$', '@']) {
                Kind::Variable
            } else {
                return None;
            };
            (kind, first.byte_range())
        }
        _ => {
            let block = child(node, "block").or_else(|| child(node, "keyframe_block_list"))?;
            let start = node.start_byte();
            let header = source[start..block.start_byte()].trim_end();
            if !header.starts_with('@') {
                return None;
            }
            (Kind::AtRule, start..start + header.len())
        }
    };
    let name = match (node.kind(), kind) {
        ("mixin_statement", _) => format!("@mixin {}", &source[selection.clone()]),
        (_, Kind::Function) => format!("@function {}", &source[selection.clone()]),
        _ => source[selection.clone()].to_owned(),
    };
    Some((name, kind, selection))
}

fn element(node: Node<'_>, source: &str) -> Option<(String, Kind, Range<usize>)> {
    if !matches!(node.kind(), "element" | "script_element" | "style_element") {
        return None;
    }
    let tag = node.named_child(0)?;
    let name = child(tag, "tag_name")?;
    let mut label = source[name.byte_range()].to_owned();
    let mut cursor = tag.walk();
    let attributes: Vec<_> = tag
        .named_children(&mut cursor)
        .filter_map(|node| attribute(node, source))
        .collect();
    for (name, value) in &attributes {
        if name.eq_ignore_ascii_case("id") && !value.is_empty() {
            label.push('#');
            label.push_str(&source[value.clone()]);
        }
    }
    for (name, value) in attributes {
        if name.eq_ignore_ascii_case("class") {
            for class in source[value].split_ascii_whitespace() {
                label.push('.');
                label.push_str(class);
            }
        }
    }
    Some((label, Kind::Element, name.byte_range()))
}

pub(crate) fn attribute<'a>(node: Node<'_>, source: &'a str) -> Option<(&'a str, Range<usize>)> {
    if node.kind() != "attribute" {
        return None;
    }
    let name = node.named_child(0)?;
    let value = node.named_child(1)?;
    let value = if value.kind() == "quoted_attribute_value" {
        child(value, "attribute_value")?
    } else {
        value
    };
    Some((&source[name.byte_range()], value.byte_range()))
}

pub(crate) fn parse(path: &Path, source: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&crate::language_for_path(path)?.grammar)
        .ok()?;
    parser.parse(source, None)
}

pub(crate) fn child<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|node| node.kind() == kind)
}

pub(crate) fn preorder(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut cursor = root.walk();
    let mut next = Some(root);
    std::iter::from_fn(move || {
        let node = next?;
        if cursor.goto_first_child() {
            next = Some(cursor.node());
        } else {
            next = loop {
                if cursor.goto_next_sibling() {
                    break Some(cursor.node());
                }
                if !cursor.goto_parent() {
                    break None;
                }
            };
        }
        Some(node)
    })
}
