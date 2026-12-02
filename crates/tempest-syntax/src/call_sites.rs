//! Syntax and byte ranges used by Change Signature.
use std::{fmt, ops::Range};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{
    TreeSnapshot,
    class_shape::{Parameter, parameter},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Function,
    Method,
    Arrow,
    Constructor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub kind: Kind,
    pub name: Range<usize>,
    pub parameters_range: Range<usize>,
    pub parameters: Vec<Parameter>,
    pub return_type: Option<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoDeclaration,
    Overload,
    Rest,
    Binding,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDeclaration => {
                "Place the caret on a function, method, const arrow or constructor."
            }
            Self::Overload => "Change Signature cannot rewrite overloaded declarations.",
            Self::Rest => "Change Signature cannot rewrite signatures with rest parameters.",
            Self::Binding => "Change Signature requires named parameters.",
        })
    }
}

pub fn signature_at(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Result<Signature, Refusal> {
    let node = node_at(tree, byte).ok_or(Refusal::NoDeclaration)?;
    for node in std::iter::successors(Some(node), Node::parent) {
        if node.kind() == "function_signature" {
            return Err(Refusal::Overload);
        }
        if matches!(
            node.kind(),
            "function_declaration" | "generator_function_declaration"
        ) {
            let name = node
                .child_by_field_name("name")
                .ok_or(Refusal::NoDeclaration)?;
            return read(node, name, Kind::Function, buffer);
        }
    }
    Err(Refusal::NoDeclaration)
}

fn node_at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    let root = tree.0.root_node();
    if byte >= root.end_byte() {
        return None;
    }
    root.named_descendant_for_byte_range(byte, byte + 1)
}

fn read(node: Node<'_>, name: Node<'_>, kind: Kind, buffer: &Buffer) -> Result<Signature, Refusal> {
    let (parameters_range, parameters) = if let Some(list) = node.child_by_field_name("parameters")
    {
        if list.has_error() {
            return Err(Refusal::NoDeclaration);
        }
        (
            list.byte_range(),
            list.named_children(&mut list.walk())
                .filter(|child| !child.is_extra())
                .map(|child| parameter(child, buffer))
                .collect::<Vec<_>>(),
        )
    } else if let Some(single) = node.child_by_field_name("parameter") {
        (single.byte_range(), vec![parameter(single, buffer)])
    } else {
        return Err(Refusal::NoDeclaration);
    };
    if parameters.iter().any(|item| item.rest) {
        return Err(Refusal::Rest);
    }
    if parameters
        .iter()
        .any(|item| item.name.as_ref().is_none_or(|name| name.text == "this"))
    {
        return Err(Refusal::Binding);
    }
    Ok(Signature {
        kind,
        name: name.byte_range(),
        parameters_range,
        parameters,
        return_type: node
            .child_by_field_name("return_type")
            .map(|node| node.byte_range()),
    })
}
