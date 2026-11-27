use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

use crate::schema::Schema;
use crate::schema::compile::{Assertions, InstanceType, Items};
use crate::syntax::scan_string;
use crate::{Document, Node, NodeKind, SchemaId, SchemaSet, Token, TokenKind, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Property,
    Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Documentation {
    pub text: String,
    pub markdown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub insert_text: String,
    /// UTF-8 byte offsets into the document used for completion.
    pub replace: Range<usize>,
    pub documentation: Option<Documentation>,
    pub deprecated: bool,
}

/// Suggests keys or literals at a UTF-8 byte offset. Use [crate::LineIndex] to
/// convert a UTF-16 LSP cursor to an offset and convert both replacement
/// endpoints back to UTF-16 positions.
pub fn complete(
    set: &SchemaSet,
    schema: SchemaId,
    document: &Document<'_>,
    offset: usize,
) -> Vec<CompletionItem> {
    if !document.source().is_char_boundary(offset) {
        return Vec::new();
    }
    let mut cursor = Cursor {
        document,
        offset,
        path: Vec::new(),
    };
    if cursor.inside_comment() {
        return Vec::new();
    }
    let site = if let Some(root) = document.root() {
        let Some(site) = cursor.locate(root) else {
            return Vec::new();
        };
        site
    } else {
        Site::Value(offset..offset)
    };

    let schemas = schemas_at_path(set, schema, cursor.path);
    match site {
        Site::Key {
            object,
            replace,
            editing,
        } => complete_keys(set, &schemas, object, replace, editing),
        Site::Value(replace) => complete_values(set, &schemas, replace),
    }
}

pub(crate) fn schemas_at_path(
    set: &SchemaSet,
    schema: SchemaId,
    path: Vec<Step<'_>>,
) -> Vec<SchemaId> {
    let mut schemas = vec![schema];
    for step in path {
        let mut children = Vec::new();
        walk(set, &schemas, |schema, _, _| {
            if let Some(assertions) = &schema.assertions {
                step.schemas(assertions, &mut children);
            }
        });
        if children.is_empty() {
            return Vec::new();
        }
        schemas = children;
    }
    schemas
}

pub(crate) enum Step<'a> {
    Property(Cow<'a, str>),
    Item(usize),
}

impl Step<'_> {
    fn schemas(&self, schema: &Assertions, output: &mut Vec<SchemaId>) {
        match self {
            Self::Property(key) => {
                let mut covered = false;
                for (name, id) in &schema.properties {
                    if name == key {
                        output.push(*id);
                        covered = true;
                    }
                }
                for pattern in &schema.pattern_properties {
                    if let Some(matching) = pattern.matching_schema(key) {
                        output.extend(matching);
                        covered = true;
                    }
                }
                if !covered {
                    output.extend(schema.additional_properties);
                }
            }
            Self::Item(index) => {
                let item =
                    schema
                        .prefix_items
                        .get(*index)
                        .copied()
                        .or_else(|| match &schema.items {
                            Some(Items::Single(id)) => Some(*id),
                            Some(Items::Tuple(ids)) => {
                                ids.get(*index).copied().or(schema.additional_items)
                            }
                            None => None,
                        });
                output.extend(item);
            }
        }
    }
}

enum Site<'a> {
    Key {
        object: Node<'a>,
        replace: Range<usize>,
        editing: Option<usize>,
    },
    Value(Range<usize>),
}

struct Cursor<'a> {
    document: &'a Document<'a>,
    offset: usize,
    path: Vec<Step<'a>>,
}

impl<'a> Cursor<'a> {
    fn locate(&mut self, node: Node<'a>) -> Option<Site<'a>> {
        let range = node.range();
        let offset = self.offset;
        if offset > range.end {
            return None;
        }
        if offset < range.start {
            return Some(Site::Value(offset..offset));
        }
        match node.kind() {
            NodeKind::Object | NodeKind::Array => {
                if offset == range.start {
                    return Some(Site::Value(offset..offset));
                }
                if offset == range.end && node.is_closed_container() {
                    return None;
                }
                if node.kind() == NodeKind::Object {
                    self.object(node)
                } else {
                    self.array(node)
                }
            }
            _ => Some(Site::Value(self.safe_replace(range))),
        }
    }

    fn object(&mut self, object: Node<'a>) -> Option<Site<'a>> {
        let offset = self.offset;
        for property in object.properties() {
            let key = property.key_range();
            if offset < key.start {
                break;
            }
            if offset <= key.end {
                return Some(Site::Key {
                    object,
                    editing: Some(key.start),
                    replace: self.safe_replace(key),
                });
            }
            let value = property.value();
            let value_range = value.range();
            if offset <= value_range.end {
                let past_colon = self.next_significant(key.end).is_some_and(|token| {
                    token.kind == TokenKind::Colon && token.range.end <= offset
                });
                if past_colon || (offset >= value_range.start && value.kind() != NodeKind::Missing)
                {
                    self.path.push(Step::Property(property.key()));
                    return self.locate(value);
                }
                return None;
            }
        }
        self.at_slot_start(object, TokenKind::LBrace)
            .then_some(Site::Key {
                object,
                replace: offset..offset,
                editing: None,
            })
    }

    fn array(&mut self, array: Node<'a>) -> Option<Site<'a>> {
        let offset = self.offset;
        let mut index = 0;
        for item in array.items() {
            let range = item.range();
            if offset < range.start {
                break;
            }
            if offset <= range.end {
                self.path.push(Step::Item(index));
                return self.locate(item);
            }
            index += 1;
        }
        if self.at_slot_start(array, TokenKind::LBracket) {
            self.path.push(Step::Item(index));
            return Some(Site::Value(offset..offset));
        }
        None
    }

    fn at_slot_start(&self, container: Node<'_>, open: TokenKind) -> bool {
        self.previous_significant(self.offset).is_some_and(|token| {
            let start = container.range().start;
            (token.kind == open && token.range.start == start)
                || (token.kind == TokenKind::Comma && token.range.start > start)
        })
    }

    fn next_significant(&self, offset: usize) -> Option<&Token> {
        let tokens = self.document.tokens();
        let start = tokens.partition_point(|token| token.range.start < offset);
        tokens[start..].iter().find(|token| !is_trivia(token))
    }

    fn previous_significant(&self, offset: usize) -> Option<&Token> {
        let tokens = self.document.tokens();
        let end = tokens.partition_point(|token| token.range.end <= offset);
        tokens[..end].iter().rev().find(|token| !is_trivia(token))
    }

    fn inside_comment(&self) -> bool {
        let tokens = self.document.tokens();
        let i = tokens.partition_point(|token| token.range.end < self.offset);
        tokens
            .get(i..)
            .unwrap_or_default()
            .iter()
            .take_while(|token| token.range.start <= self.offset)
            .any(|token| match token.kind {
                TokenKind::LineComment => token.range.start < self.offset,
                TokenKind::BlockComment => {
                    token.range.start < self.offset && self.offset < token.range.end
                }
                _ => false,
            })
    }

    fn safe_replace(&self, range: Range<usize>) -> Range<usize> {
        let source = self.document.source();
        let raw = &source[range.clone()];
        if raw.starts_with(['"', '\'']) && !scan_string(raw).1 {
            // The lexer stopped at EOL, so structural tokens may have been
            // consumed as part of this unfinished string.
            let suffix = &source[self.offset..range.end];
            let end = self.offset + suffix.find(['}', ']', ',', ':']).unwrap_or(0);
            range.start..end
        } else {
            range
        }
    }
}

fn is_trivia(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
    )
}

/// The first explicit annotation on a reference path wins. Store the schema
/// that supplied it so following a long reference chain need not clone values.
#[derive(Clone, Default)]
pub(crate) struct Metadata {
    description: Option<Arc<Schema>>,
    enum_descriptions: Option<Arc<Schema>>,
    deprecated: Option<bool>,
    hidden: Option<bool>,
    default_value: Option<Arc<Schema>>,
    examples: Option<Arc<Schema>>,
}

impl Metadata {
    fn inherit(&mut self, schema: &Arc<Schema>) {
        let annotations = &schema.annotations;
        if annotations.markdown_description.is_some() || annotations.description.is_some() {
            self.description.get_or_insert_with(|| Arc::clone(schema));
        }
        if annotations.markdown_enum_descriptions.is_some()
            || annotations.enum_descriptions.is_some()
        {
            self.enum_descriptions
                .get_or_insert_with(|| Arc::clone(schema));
        }
        if annotations.default_value.is_some() {
            self.default_value.get_or_insert_with(|| Arc::clone(schema));
        }
        if annotations.examples.is_some() {
            self.examples.get_or_insert_with(|| Arc::clone(schema));
        }
        self.deprecated = self.deprecated.or(annotations.deprecated);
        self.hidden = self.hidden.or(annotations.do_not_suggest);
    }

    pub(crate) fn enum_documentation(&self, index: usize) -> Option<Documentation> {
        let annotations = &self.enum_descriptions.as_ref()?.annotations;
        let item = |list: &Option<Vec<String>>| {
            list.as_ref().and_then(|values| values.get(index)).cloned()
        };
        if let Some(text) = item(&annotations.markdown_enum_descriptions) {
            return Some(Documentation {
                text,
                markdown: true,
            });
        }
        item(&annotations.enum_descriptions).map(|text| Documentation {
            text,
            markdown: false,
        })
    }

    pub(crate) fn documentation(&self, enum_index: Option<usize>) -> Option<Documentation> {
        if let Some(documentation) = enum_index.and_then(|index| self.enum_documentation(index)) {
            return Some(documentation);
        }
        let annotations = &self.description.as_ref()?.annotations;
        if let Some(text) = &annotations.markdown_description {
            return Some(Documentation {
                text: text.clone(),
                markdown: true,
            });
        }
        annotations.description.clone().map(|text| Documentation {
            text,
            markdown: false,
        })
    }
}

pub(crate) fn walk(
    set: &SchemaSet,
    seeds: &[SchemaId],
    mut visit: impl FnMut(&Arc<Schema>, &Metadata, bool),
) {
    let mut visited = HashSet::new();
    let mut pending: Vec<_> = seeds
        .iter()
        .rev()
        .map(|&id| (id, Metadata::default()))
        .collect();
    while let Some((id, inherited)) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(schema) = set.schema(id) else {
            continue;
        };
        let mut effective = inherited.clone();
        effective.inherit(&schema);
        let reference = schema
            .reference
            .as_deref()
            .and_then(|reference| set.lookup(reference))
            .filter(|target| !visited.contains(target));
        visit(&schema, &effective, reference.is_some());
        if let Some(rules) = &schema.assertions {
            let alternatives = rules
                .all_of
                .iter()
                .chain(&rules.any_of)
                .chain(&rules.one_of)
                .chain(rules.if_schema.iter())
                .chain(rules.then_schema.iter())
                .chain(rules.else_schema.iter());
            pending.extend(alternatives.rev().map(|&id| (id, inherited.clone())));
        }
        if let Some(target) = reference {
            pending.push((target, effective));
        }
    }
}

fn complete_keys(
    set: &SchemaSet,
    schemas: &[SchemaId],
    object: Node<'_>,
    replace: Range<usize>,
    editing: Option<usize>,
) -> Vec<CompletionItem> {
    let existing: HashSet<_> = object
        .properties()
        .filter(|property| Some(property.key_range().start) != editing)
        .map(|property| property.key())
        .collect();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    walk(set, schemas, |schema, _, _| {
        let Some(assertions) = &schema.assertions else {
            return;
        };
        for (key, id) in &assertions.properties {
            if existing.contains(key.as_str()) || seen.contains(key) {
                continue;
            }
            let mut metadata = Metadata::default();
            walk(set, &[*id], |schema, _, _| metadata.inherit(schema));
            if metadata.hidden == Some(true) {
                continue;
            }
            seen.insert(key.clone());
            let mut insert_text = String::new();
            write_quoted(&mut insert_text, key);
            items.push(CompletionItem {
                label: key.clone(),
                kind: CompletionKind::Property,
                insert_text,
                replace: replace.clone(),
                documentation: metadata.documentation(None),
                deprecated: metadata.deprecated.unwrap_or(false),
            });
        }
    });
    items
}

fn complete_values(
    set: &SchemaSet,
    schemas: &[SchemaId],
    replace: Range<usize>,
) -> Vec<CompletionItem> {
    let mut explicit = ValueItems::new(&replace);
    let mut fallback = ValueItems::new(&replace);
    let mut emitted_annotations = HashSet::new();
    walk(set, schemas, |schema, metadata, follows_reference| {
        if let Some(assertions) = &schema.assertions {
            for (index, value) in assertions.enumeration.iter().flatten().enumerate() {
                explicit.add(value, metadata, Some(index));
            }
            if let Some(value) = &assertions.constant {
                explicit.add(value, metadata, None);
            }
        }

        if !follows_reference
            && let Some(schema) = &metadata.default_value
            && emitted_annotations.insert((Arc::as_ptr(schema), false))
            && let Some(value) = &schema.annotations.default_value
        {
            fallback.add(value, metadata, None);
        }
        if !follows_reference
            && let Some(schema) = &metadata.examples
            && emitted_annotations.insert((Arc::as_ptr(schema), true))
        {
            for value in schema.annotations.examples.iter().flatten() {
                fallback.add(value, metadata, None);
            }
        }
        if let Some(assertions) = &schema.assertions {
            if assertions.types.contains(&InstanceType::Boolean) {
                fallback.add(&Value::Bool(true), metadata, None);
                fallback.add(&Value::Bool(false), metadata, None);
            }
            if assertions.types.contains(&InstanceType::Null) {
                fallback.add(&Value::Null, metadata, None);
            }
        }
    });
    for item in fallback.items {
        explicit.insert(item);
    }
    explicit.items
}

struct ValueItems<'a> {
    items: Vec<CompletionItem>,
    seen: HashMap<String, usize>,
    replace: &'a Range<usize>,
}

impl<'a> ValueItems<'a> {
    fn new(replace: &'a Range<usize>) -> Self {
        Self {
            items: Vec::new(),
            seen: HashMap::new(),
            replace,
        }
    }

    fn add(&mut self, value: &Value, metadata: &Metadata, enum_index: Option<usize>) {
        let mut literal = String::new();
        write_value(&mut literal, value);
        self.insert(CompletionItem {
            label: literal.clone(),
            kind: CompletionKind::Value,
            insert_text: literal,
            replace: self.replace.clone(),
            documentation: metadata.documentation(enum_index),
            deprecated: metadata.deprecated.unwrap_or(false),
        });
    }

    fn insert(&mut self, item: CompletionItem) {
        if let Some(&index) = self.seen.get(&item.label) {
            let existing = &mut self.items[index];
            if existing.documentation.is_none() {
                existing.documentation = item.documentation;
            }
        } else {
            self.seen.insert(item.label.clone(), self.items.len());
            self.items.push(item);
        }
    }
}

fn write_value(output: &mut String, value: &Value) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => write!(output, "{value}").unwrap(),
        Value::String(value) => write_quoted(output, value),
        Value::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_value(output, value);
            }
            output.push(']');
        }
        Value::Object(properties) => {
            output.push('{');
            for (index, (key, value)) in properties.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_quoted(output, key);
                output.push(':');
                write_value(output, value);
            }
            output.push('}');
        }
    }
}

fn write_quoted(output: &mut String, value: &str) {
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            c if c < '\u{20}' => write!(output, "\\u{:04x}", c as u32).unwrap(),
            c => output.push(c),
        }
    }
    output.push('"');
}
