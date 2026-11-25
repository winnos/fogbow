use std::borrow::Cow;
use std::collections::HashMap;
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
    pub(super) closed: bool,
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

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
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
        Node {
            source: self.source,
            nodes: &self.nodes,
            id,
        }
    }
}

/// An owned copy of the syntax nodes used by the schema compiler to resolve
/// pointers to arbitrary locations without reparsing or retaining trivia.
pub(crate) struct RetainedTree {
    source: Box<str>,
    nodes: Vec<Entry<'static>>,
    wide_objects: HashMap<usize, HashMap<String, usize>>,
}

impl RetainedTree {
    pub(crate) fn new(document: Document<'_>) -> Self {
        let mut wide_objects = HashMap::new();
        let nodes = document
            .nodes
            .into_iter()
            .enumerate()
            .map(|(id, entry)| {
                let data = match entry.data {
                    Data::Object(members) => {
                        // A definitions table can have thousands of pointer targets.
                        if members.len() >= 32 {
                            let index = members
                                .iter()
                                .filter_map(|member| match member {
                                    Member::Property { key, value, .. } => {
                                        Some((key.to_string(), *value))
                                    }
                                    Member::Error => None,
                                })
                                .collect();
                            wide_objects.insert(id, index);
                        }
                        Data::Object(
                            members
                                .into_iter()
                                .map(|member| match member {
                                    Member::Property {
                                        key,
                                        key_range,
                                        value,
                                    } => Member::Property {
                                        key: Cow::Owned(key.into_owned()),
                                        key_range,
                                        value,
                                    },
                                    Member::Error => Member::Error,
                                })
                                .collect(),
                        )
                    }
                    Data::Array(items) => Data::Array(items),
                    Data::String(value) => Data::String(Cow::Owned(value.into_owned())),
                    Data::Number(value) => Data::Number(value),
                    Data::Bool(value) => Data::Bool(value),
                    Data::Null => Data::Null,
                    Data::Missing => Data::Missing,
                    Data::Error => Data::Error,
                };
                Entry {
                    data,
                    range: entry.range,
                    parent: entry.parent,
                    closed: entry.closed,
                }
            })
            .collect();
        Self {
            source: document.source.into(),
            nodes,
            wide_objects,
        }
    }

    pub(crate) fn node(&self, id: usize) -> Node<'_> {
        Node {
            source: &self.source,
            nodes: &self.nodes,
            id,
        }
    }

    pub(crate) fn property<'a>(&'a self, node: Node<'a>, key: &str) -> Option<Node<'a>> {
        match self.wide_objects.get(&node.id) {
            Some(index) => index.get(key).map(|&id| self.node(id)),
            None => node.get(key).map(|property| property.value()),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Node<'d> {
    source: &'d str,
    nodes: &'d [Entry<'d>],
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
        self.entry().parent.map(|id| self.node(id))
    }

    pub fn properties(&self) -> impl DoubleEndedIterator<Item = Property<'d>> + use<'d> {
        let members = match &self.entry().data {
            Data::Object(members) => members.as_slice(),
            _ => &[],
        };
        let node = *self;
        members.iter().filter_map(move |member| match member {
            Member::Property {
                key,
                key_range,
                value,
            } => Some(Property {
                key,
                key_range,
                value: node.node(*value),
            }),
            Member::Error => None,
        })
    }

    /// Returns the last occurrence of a duplicate key.
    pub fn get(&self, key: &str) -> Option<Property<'d>> {
        self.properties().rev().find(|property| property.key == key)
    }

    pub fn items(&self) -> impl ExactSizeIterator<Item = Node<'d>> + DoubleEndedIterator + use<'d> {
        let items = match &self.entry().data {
            Data::Array(items) => items.as_slice(),
            _ => &[],
        };
        let node = *self;
        items.iter().map(move |id| node.node(*id))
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
        (self.kind() == NodeKind::Number).then(|| &self.source[self.range()])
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
                        Some((key.to_string(), self.node(*value).to_value()?))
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
        &self.nodes[self.id]
    }

    pub(crate) fn id(&self) -> usize {
        self.id
    }

    pub(crate) fn is_closed_container(&self) -> bool {
        self.entry().closed
    }

    fn node(&self, id: usize) -> Node<'d> {
        Node { id, ..*self }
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

    pub(crate) fn has_complete_name(&self) -> bool {
        let raw = &self.value.source[self.key_range()];
        !raw.starts_with(['"', '\'']) || super::scan_string(raw).1
    }
}
