use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use crate::{Diagnostic, Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Json,
    Jsonc,
    Json5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
    Missing,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

pub struct Document<'s> {
    pub(super) source: &'s str,
    pub(super) mode: Mode,
    pub(super) nodes: Vec<Entry<'s>>,
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) tokens: Vec<Token>,
}

pub(super) struct Entry<'s> {
    pub(super) parent: Option<usize>,
    pub(super) range: Range<usize>,
    pub(super) data: Data<'s>,
}

pub(super) enum Data<'s> {
    Object(Vec<Member<'s>>),
    Array(Vec<usize>),
    String(Cow<'s, str>),
    Number(f64),
    Bool(bool),
    Null,
    Missing,
    Error,
}

pub(super) enum Member<'s> {
    Property {
        key: Cow<'s, str>,
        key_range: Range<usize>,
        value: usize,
    },
    Error,
}

impl<'s> Document<'s> {
    pub fn source(&self) -> &'s str {
        self.source
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn root(&self) -> Option<Node<'_>> {
        (!self.nodes.is_empty()).then(|| self.node(0))
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Finds the innermost nonempty node covering this UTF-8 byte offset.
    pub fn node_at(&self, offset: usize) -> Option<Node<'_>> {
        let index = self
            .nodes
            .partition_point(|node| node.range.start <= offset);
        let mut candidate = Some(index.checked_sub(1)?);
        while let Some(id) = candidate {
            let entry = &self.nodes[id];
            if entry.range.contains(&offset) {
                return Some(self.node(id));
            }
            candidate = entry.parent;
        }
        None
    }

    fn node(&self, id: usize) -> Node<'_> {
        Node { document: self, id }
    }
}

#[derive(Clone, Copy)]
pub struct Node<'d> {
    document: &'d Document<'d>,
    id: usize,
}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("kind", &self.kind())
            .field("range", &self.range())
            .finish()
    }
}

impl<'d> Node<'d> {
    pub fn kind(&self) -> NodeKind {
        match self.entry().data {
            Data::Object(_) => NodeKind::Object,
            Data::Array(_) => NodeKind::Array,
            Data::String(_) => NodeKind::String,
            Data::Number(_) => NodeKind::Number,
            Data::Bool(_) => NodeKind::Bool,
            Data::Null => NodeKind::Null,
            Data::Missing => NodeKind::Missing,
            Data::Error => NodeKind::Error,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.entry().range.clone()
    }

    pub fn parent(&self) -> Option<Node<'d>> {
        self.entry().parent.map(|id| self.document.node(id))
    }

    pub fn properties(&self) -> impl DoubleEndedIterator<Item = Property<'d>> {
        let members = match &self.entry().data {
            Data::Object(members) => members.as_slice(),
            _ => &[],
        };
        let document = self.document;
        members.iter().filter_map(move |member| match member {
            Member::Property {
                key,
                key_range,
                value,
            } => Some(Property {
                key,
                key_range,
                value: document.node(*value),
            }),
            Member::Error => None,
        })
    }

    /// Returns the last occurrence of a duplicate key.
    pub fn get(&self, key: &str) -> Option<Property<'d>> {
        self.properties().rev().find(|property| property.key == key)
    }

    pub fn items(&self) -> impl ExactSizeIterator<Item = Node<'d>> + DoubleEndedIterator {
        let items = match &self.entry().data {
            Data::Array(items) => items.as_slice(),
            _ => &[],
        };
        let document = self.document;
        items.iter().map(move |id| document.node(*id))
    }

    pub fn string(&self) -> Option<Cow<'d, str>> {
        match &self.entry().data {
            Data::String(value) => Some(Cow::Borrowed(value.as_ref())),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self.entry().data {
            Data::Number(value) => Some(value),
            _ => None,
        }
    }

    pub fn number_text(&self) -> Option<&'d str> {
        (self.kind() == NodeKind::Number).then(|| &self.document.source[self.range()])
    }

    pub fn boolean(&self) -> Option<bool> {
        match self.entry().data {
            Data::Bool(value) => Some(value),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Option<Value> {
        Some(match &self.entry().data {
            Data::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|member| {
                        let Member::Property { key, value, .. } = member else {
                            return None;
                        };
                        Some((key.to_string(), self.document.node(*value).to_value()?))
                    })
                    .collect::<Option<_>>()?,
            ),
            Data::Array(_) => Value::Array(
                self.items()
                    .map(|item| item.to_value())
                    .collect::<Option<_>>()?,
            ),
            Data::String(value) => Value::String(value.to_string()),
            Data::Number(value) => Value::Number(*value),
            Data::Bool(value) => Value::Bool(*value),
            Data::Null => Value::Null,
            Data::Missing | Data::Error => return None,
        })
    }

    fn entry(&self) -> &'d Entry<'d> {
        &self.document.nodes[self.id]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Property<'d> {
    key: &'d str,
    key_range: &'d Range<usize>,
    value: Node<'d>,
}

impl<'d> Property<'d> {
    pub fn key(&self) -> Cow<'d, str> {
        Cow::Borrowed(self.key)
    }

    pub fn key_range(&self) -> Range<usize> {
        self.key_range.clone()
    }

    pub fn value(&self) -> Node<'d> {
        self.value
    }

    pub fn range(&self) -> Range<usize> {
        self.key_range.start..self.value.range().end
    }
}
