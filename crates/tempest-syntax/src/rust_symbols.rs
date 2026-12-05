//! Local outline for Rust source files.
use std::{ops::Range, path::Path};
use tree_sitter::Node;

use crate::web_symbols::{Kind, LIMIT, Symbol, parse, preorder};

pub fn supports(path: &Path) -> bool {
    crate::language_for_path(path).is_some_and(|language| language.id == "rust")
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
        "mod_item" if node.child_by_field_name("body").is_some() => Kind::Module,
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
}
