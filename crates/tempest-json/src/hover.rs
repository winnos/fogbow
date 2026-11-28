use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use crate::complete::{Step, schemas_at_path, walk};
use crate::{Document, Documentation, Node, NodeKind, SchemaId, SchemaSet, TokenKind, Value};

#[derive(Debug, PartialEq, Eq)]
pub struct Hover {
    /// Half-open UTF-8 byte offsets into the document.
    pub range: Range<usize>,
    pub markdown: String,
}

/// Finds schema documentation for the key or value under a UTF-8 byte offset.
pub fn hover(
    set: &SchemaSet,
    schema: SchemaId,
    document: &Document<'_>,
    offset: usize,
) -> Option<Hover> {
    if !document.source().is_char_boundary(offset) {
        return None;
    }
    let tokens = document.tokens();
    let index = tokens.partition_point(|token| token.range.end <= offset);
    let token = tokens.get(index)?;
    if !token.range.contains(&offset)
        || matches!(
            token.kind,
            TokenKind::Whitespace
                | TokenKind::LineComment
                | TokenKind::BlockComment
                | TokenKind::Colon
                | TokenKind::Comma
        )
    {
        return None;
    }
    let mut path = Vec::new();
    let (range, value) = locate(document.root()?, offset, &mut path)?;
    let schemas = schemas_at_path(set, schema, path);
    let mut parts = Vec::new();
    let mut seen = HashSet::new();
    let mut deprecation = Vec::new();
    let mut deprecated = false;
    let mut literal = None;
    let mut push = |text: String| {
        if !text.trim().is_empty() && seen.insert(text.clone()) {
            parts.push(text);
        }
    };
    walk(set, &schemas, |schema, metadata, _| {
        let annotations = &schema.annotations;
        if let Some(title) = annotations
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            push(format!("**{}**", plain_markdown(title)));
        }
        if let Some(description) = metadata.documentation(None) {
            push(documentation_markdown(description));
        }
        if let Some(values) = schema
            .assertions
            .as_ref()
            .and_then(|assertions| assertions.enumeration.as_ref())
            && let Some(literal) =
                literal.get_or_insert_with(|| value.and_then(|node| node.to_value()))
            && let Some(index) = values
                .iter()
                .position(|value| matches_literal(value, literal))
            && let Some(description) = metadata.enum_documentation(index)
        {
            push(documentation_markdown(description));
        }
        if let Some(message) = annotations
            .deprecation_message
            .as_ref()
            .filter(|message| !message.trim().is_empty())
        {
            deprecation.push(message.clone());
        }
        deprecated |= annotations.deprecated == Some(true);
    });
    if deprecation.is_empty() && deprecated {
        push("Deprecated.".into());
    }
    for message in deprecation {
        push(message);
    }
    (!parts.is_empty()).then(|| Hover {
        range,
        markdown: parts.join("\n\n"),
    })
}

fn locate<'a>(
    node: Node<'a>,
    offset: usize,
    path: &mut Vec<Step<'a>>,
) -> Option<(Range<usize>, Option<Node<'a>>)> {
    let range = node.range();
    if !range.contains(&offset) || matches!(node.kind(), NodeKind::Missing | NodeKind::Error) {
        return None;
    }
    if offset == range.start || (offset + 1 == range.end && node.is_closed_container()) {
        return Some((range, Some(node)));
    }
    match node.kind() {
        NodeKind::Object => {
            for property in node
                .properties()
                .filter(|property| property.has_complete_name())
            {
                if property.key_range().contains(&offset) {
                    path.push(Step::Property(property.key()));
                    return Some((property.key_range(), None));
                }
                let value = property.value();
                if value.range().contains(&offset) {
                    path.push(Step::Property(property.key()));
                    return locate(value, offset, path);
                }
            }
            None
        }
        NodeKind::Array => {
            let (index, item) = node
                .items()
                .enumerate()
                .find(|(_, item)| item.range().contains(&offset))?;
            path.push(Step::Item(index));
            locate(item, offset, path)
        }
        _ => Some((range, Some(node))),
    }
}

fn matches_literal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| matches_literal(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            let left: BTreeMap<_, _> = left.iter().map(|(key, value)| (key, value)).collect();
            let right: BTreeMap<_, _> = right.iter().map(|(key, value)| (key, value)).collect();
            left.len() == right.len()
                && left
                    .into_iter()
                    .zip(right)
                    .all(|((left_key, left), (right_key, right))| {
                        left_key == right_key && matches_literal(left, right)
                    })
        }
        _ => left == right,
    }
}

fn documentation_markdown(documentation: Documentation) -> String {
    if documentation.markdown {
        documentation.text
    } else {
        plain_markdown(&documentation.text)
    }
}

fn plain_markdown(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if "\\`*_[]<>".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}
