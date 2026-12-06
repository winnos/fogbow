//! Local outline for Rust source files.
use std::{ops::Range, path::Path};
use tempest_text::Buffer;
use tree_sitter::{Node, Tree};

use crate::{
    TreeSnapshot,
    web_symbols::{Kind, LIMIT, Symbol, child, parse, preorder},
};

pub fn supports(path: &Path) -> bool {
    crate::language_for_path(path).is_some_and(|language| language.id == "rust")
}

pub fn main_row(source: &str) -> Option<usize> {
    let tree = parse(Path::new("main.rs"), source)?;
    find_main_row(&tree, |range| source.get(range) == Some("main"))
}

pub fn main_row_in_snapshot(tree: &TreeSnapshot, buffer: &Buffer) -> Option<usize> {
    find_main_row(&tree.0, |range| {
        range.len() == "main".len()
            && buffer
                .slice(range)
                .is_ok_and(|name| name.to_string() == "main")
    })
}

fn find_main_row(tree: &Tree, is_main: impl Fn(Range<usize>) -> bool) -> Option<usize> {
    #[cfg(any(test, feature = "test-support"))]
    MAIN_SCANS.with(|scans| scans.set(scans.get() + 1));
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor).find_map(|node| {
        (node.kind() == "function_item"
            && node
                .child_by_field_name("name")
                .is_some_and(|name| is_main(name.byte_range())))
        .then(|| node.start_position().row)
    })
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static MAIN_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn main_scans() -> usize {
    MAIN_SCANS.with(std::cell::Cell::get)
}

pub fn outline(path: &Path, source: &str) -> (Vec<Symbol>, bool) {
    if !supports(path) {
        return (Vec::new(), false);
    }
    let Some(tree) = parse(path, source) else {
        return (Vec::new(), false);
    };
    let mut symbols = Vec::new();
    let mut ancestors = Vec::new();
    for node in preorder(tree.root_node()) {
        let Some((name, kind, selection)) = row(node, source) else {
            continue;
        };
        if symbols.len() == LIMIT {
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

fn row(node: Node<'_>, source: &str) -> Option<(String, Kind, Range<usize>)> {
    let kind = match node.kind() {
        "function_item" | "function_signature_item" => {
            let owner = node.parent().and_then(|body| body.parent());
            if owner.is_some_and(|owner| matches!(owner.kind(), "impl_item" | "trait_item")) {
                Kind::Method
            } else {
                Kind::Function
            }
        }
        "struct_item" => Kind::Struct,
        "enum_item" => Kind::Enum,
        "trait_item" => Kind::Trait,
        "impl_item" => return impl_row(node, source),
        "mod_item" => Kind::Module,
        "const_item" => Kind::Constant,
        _ => return None,
    };
    let selection = node.child_by_field_name("name")?.byte_range();
    (!selection.is_empty()).then(|| (source[selection.clone()].to_owned(), kind, selection))
}

fn impl_row(node: Node<'_>, source: &str) -> Option<(String, Kind, Range<usize>)> {
    let selection = node.child_by_field_name("type")?.byte_range();
    if selection.is_empty() {
        return None;
    }
    let target = &source[selection.clone()];
    let label = if let Some(trait_name) = node.child_by_field_name("trait") {
        format!("impl {} for {target}", &source[trait_name.byte_range()])
    } else {
        format!("impl {target}")
    };
    Some((label, Kind::Impl, selection))
}

/// A Rust test function or an inline module containing tests.
pub struct TestItem {
    pub name: String,
    pub line: u32,
    pub ignored: bool,
    pub children: Vec<TestItem>,
}

/// List test declarations with their in-file module hierarchy and 1-based lines.
pub fn test_items(path: &Path, source: &str) -> Vec<TestItem> {
    if path.extension().is_none_or(|extension| extension != "rs") {
        return Vec::new();
    }
    let Some(tree) = parse(path, source) else {
        return Vec::new();
    };
    let root = tree.root_node();
    tests_in(root, &mut preorder(root).peekable(), source)
}

fn tests_in<'tree>(
    owner: Node<'tree>,
    nodes: &mut std::iter::Peekable<impl Iterator<Item = Node<'tree>>>,
    source: &str,
) -> Vec<TestItem> {
    let mut tests = Vec::new();
    while let Some(node) = nodes.next_if(|node| node.start_byte() < owner.end_byte()) {
        if !matches!(node.kind(), "mod_item" | "function_item") || node.parent() != Some(owner) {
            continue;
        }
        let Some(name) = node
            .child_by_field_name("name")
            .filter(|name| !name.is_missing())
        else {
            continue;
        };
        let Ok(line) = u32::try_from(node.start_position().row + 1) else {
            continue;
        };
        let (ignored, children) = if node.kind() == "mod_item" {
            let Some(body) = node.child_by_field_name("body") else {
                continue;
            };
            let children = tests_in(body, nodes, source);
            if children.is_empty() {
                continue;
            }
            (false, children)
        } else {
            let (test, ignored) = test_attributes(node, source);
            if !test {
                continue;
            }
            (ignored, Vec::new())
        };
        tests.push(TestItem {
            name: source[name.byte_range()].to_owned(),
            line,
            ignored,
            children,
        });
    }
    tests
}

fn test_attributes(node: Node<'_>, source: &str) -> (bool, bool) {
    let mut test = false;
    let mut ignored = false;
    let mut previous = node.prev_named_sibling();
    while let Some(sibling) = previous {
        match sibling.kind() {
            "attribute_item" => match child(sibling, "attribute")
                .and_then(|attribute| {
                    attribute
                        .named_children(&mut attribute.walk())
                        .find(|node| !node.is_extra())
                })
                .map(|path| {
                    let last = path.child_by_field_name("name");
                    let name = &source[last.unwrap_or(path).byte_range()];
                    (name.strip_prefix("r#").unwrap_or(name), last.is_some())
                }) {
                Some(("test", _)) => test = true,
                Some(("ignore", false)) => ignored = true,
                _ => {}
            },
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        previous = sibling.prev_named_sibling();
    }
    (test, ignored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_symbols_include_names_kinds_depths_and_selection_ranges() {
        let source = "\
mod helpers {
    pub struct Widget;
    pub enum Choice { First, Second }
    pub trait Draw { fn draw(&self); }
    impl Draw for Widget { fn draw(&self) {} }
    impl Widget { fn new() -> Self { Widget } }
    const LIMIT: usize = 10;
    fn standalone() {}
}
mod external;
fn main() {}";
        let (rows, truncated) = outline(Path::new("lib.rs"), source);
        assert!(!truncated);
        let actual: Vec<_> = rows
            .iter()
            .map(|row| {
                assert!(row.range.start <= row.selection.start);
                assert!(row.selection.end <= row.range.end);
                (
                    row.name.as_str(),
                    row.kind,
                    row.depth,
                    &source[row.selection.clone()],
                )
            })
            .collect();
        assert_eq!(
            actual,
            [
                ("helpers", Kind::Module, 0, "helpers"),
                ("Widget", Kind::Struct, 1, "Widget"),
                ("Choice", Kind::Enum, 1, "Choice"),
                ("Draw", Kind::Trait, 1, "Draw"),
                ("draw", Kind::Method, 2, "draw"),
                ("impl Draw for Widget", Kind::Impl, 1, "Widget"),
                ("draw", Kind::Method, 2, "draw"),
                ("impl Widget", Kind::Impl, 1, "Widget"),
                ("new", Kind::Method, 2, "new"),
                ("LIMIT", Kind::Constant, 1, "LIMIT"),
                ("standalone", Kind::Function, 1, "standalone"),
                ("external", Kind::Module, 0, "external"),
                ("main", Kind::Function, 0, "main"),
            ]
        );
        let implementation = "impl Draw for Widget { fn draw(&self) {} }";
        let start = source.find(implementation).unwrap();
        assert_eq!(rows[5].range, start..start + implementation.len());
    }

    #[test]
    fn rust_symbols_report_truncation_only_when_a_row_is_omitted() {
        let item = "fn item() {}\n";
        let mut source = item.repeat(LIMIT);
        let path = Path::new("lib.rs");
        let (rows, truncated) = outline(path, &source);
        assert_eq!(rows.len(), LIMIT);
        assert!(!truncated);

        source.push_str("fn overflow() {}\n");
        let (rows, truncated) = outline(path, &source);
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows.last().unwrap().name, "item");
        assert!(truncated);
    }

    #[test]
    fn rust_symbols_main_is_a_top_level_function() {
        let nested = "mod nested { fn main() {} }\nimpl App { fn main() {} }\n";
        assert_eq!(main_row(nested), None);
        assert_eq!(
            main_row(&format!("{nested}#[allow(dead_code)]\nfn main() {{}}")),
            Some(3)
        );
        assert_eq!(main_row("// fn main() {}\nfn maintain() {}"), None);
    }
}
