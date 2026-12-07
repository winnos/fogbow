//! Local Python symbols for Structure and caret navigation.
use crate::web_symbols::preorder;
use std::ops::Range;
use tree_sitter::{Node, Parser};

pub use crate::web_symbols::LIMIT;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Class,
    Function,
    Method,
    Variable,
}

#[derive(Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    pub range: Range<usize>,
    pub selection: Range<usize>,
    pub depth: u16,
}

pub fn outline(source: &str) -> (Vec<Symbol>, bool) {
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .is_err()
    {
        return (Vec::new(), false);
    }
    let Some(tree) = parser.parse(source, None) else {
        return (Vec::new(), false);
    };
    let mut symbols = Vec::new();
    let mut ancestors = Vec::new();
    for node in preorder(tree.root_node()) {
        while ancestors
            .last()
            .is_some_and(|&(end, _)| end <= node.start_byte())
        {
            ancestors.pop();
        }
        let definition = match node.kind() {
            "decorated_definition" => node.child_by_field_name("definition"),
            "class_definition" | "function_definition"
                if node
                    .parent()
                    .is_none_or(|parent| parent.kind() != "decorated_definition") =>
            {
                Some(node)
            }
            _ => None,
        };
        if let Some(definition) = definition
            && let Some(name) = definition
                .child_by_field_name("name")
                .filter(|name| !name.is_missing())
        {
            if symbols.len() == LIMIT {
                return (symbols, true);
            }
            let kind = if definition.kind() == "class_definition" {
                Kind::Class
            } else if ancestors
                .last()
                .is_some_and(|&(_, kind)| kind == Kind::Class)
            {
                Kind::Method
            } else {
                Kind::Function
            };
            let range = node.byte_range();
            symbols.push(symbol(
                source,
                kind,
                range.clone(),
                name,
                ancestors.len() as u16,
            ));
            ancestors.push((range.end, kind));
        } else if node.kind() == "assignment"
            && ancestors.is_empty()
            && let Some(left) = node.child_by_field_name("left")
            && !left.is_missing()
        {
            if left.kind() == "identifier"
                && node
                    .child_by_field_name("right")
                    .is_none_or(|right| right.kind() != "assignment")
            {
                if symbols.len() == LIMIT {
                    return (symbols, true);
                }
                symbols.push(symbol(source, Kind::Variable, node.byte_range(), left, 0));
                continue;
            }
            let mut bindings = vec![left];
            while let Some(target) = bindings.pop() {
                match target.kind() {
                    "identifier" if !target.is_missing() => {
                        if symbols.len() == LIMIT {
                            return (symbols, true);
                        }
                        symbols.push(symbol(
                            source,
                            Kind::Variable,
                            target.byte_range(),
                            target,
                            0,
                        ));
                    }
                    "pattern_list" | "list_pattern" | "tuple_pattern" | "list_splat_pattern" => {
                        let mut cursor = target.walk();
                        let start = bindings.len();
                        bindings.extend(target.named_children(&mut cursor));
                        bindings[start..].reverse();
                    }
                    _ => {}
                }
            }
        }
    }
    (symbols, false)
}

fn symbol(source: &str, kind: Kind, range: Range<usize>, name: Node<'_>, depth: u16) -> Symbol {
    let selection = name.byte_range();
    Symbol {
        name: source[selection.clone()].to_owned(),
        kind,
        range,
        selection,
        depth,
    }
}
