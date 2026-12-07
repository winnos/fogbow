use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use regex::{Regex, RegexBuilder};

use crate::{Node, NodeKind, Value};

use super::refs::{decode_fragment, resolve, split_fragment};
use super::{Draft, SchemaError, SchemaId, without_userinfo};

#[derive(Clone, Copy, Default)]
pub(super) enum Dialect {
    Legacy,
    #[default]
    Draft7,
    Draft2020,
}

impl Dialect {
    pub(crate) fn from_uri(uri: &str) -> Option<Self> {
        let uri = split_fragment(uri).0;
        match uri
            .strip_prefix("https://")
            .or_else(|| uri.strip_prefix("http://"))?
        {
            "json-schema.org/draft-04/schema" | "json-schema.org/draft-06/schema" => {
                Some(Self::Legacy)
            }
            "json-schema.org/draft-07/schema" | "json-schema.org/schema" => Some(Self::Draft7),
            "json-schema.org/draft/2019-09/schema" | "json-schema.org/draft/2020-12/schema" => {
                Some(Self::Draft2020)
            }
            _ => None,
        }
    }

    fn draft(self) -> Draft {
        match self {
            Self::Legacy | Self::Draft7 => Draft::Draft7,
            Self::Draft2020 => Draft::Draft2020,
        }
    }
}

#[derive(Clone)]
pub(super) struct Context {
    pub dialect: Dialect,
    pub base: Arc<str>,
}

#[derive(Default)]
pub(super) struct Cache {
    pub schemas: HashMap<usize, Located>,
    pub resources: HashMap<String, usize>,
}

pub(super) struct Located {
    pub schema: Arc<Schema>,
    pub context: Context,
}

pub(crate) struct Schema {
    pub draft: Draft,
    pub boolean: Option<bool>,
    pub reference: Option<String>,
    pub annotations: Annotations,
    pub assertions: Option<Box<Assertions>>,
}

#[derive(Default)]
pub(crate) struct Annotations {
    pub title: Option<String>,
    pub description: Option<String>,
    pub markdown_description: Option<String>,
    pub deprecated: Option<bool>,
    pub deprecation_message: Option<String>,
    pub enum_descriptions: Option<Vec<String>>,
    pub markdown_enum_descriptions: Option<Vec<String>>,
    pub do_not_suggest: Option<bool>,
    pub default_value: Option<Value>,
    pub examples: Option<Vec<Value>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstanceType {
    Object,
    Array,
    String,
    Number,
    Integer,
    Boolean,
    Null,
}

pub(crate) enum Items {
    Single(SchemaId),
    Tuple(Vec<SchemaId>),
}

/// An unsupported ECMA pattern matches every key for coverage, with no
/// subschema to apply. This also covers keys for unevaluatedProperties.
pub(crate) enum PatternProperty {
    Compiled { regex: Regex, schema: SchemaId },
    Unsupported,
}

impl PatternProperty {
    pub fn matching_schema(&self, key: &str) -> Option<Option<SchemaId>> {
        match self {
            Self::Compiled { regex, schema } => regex.is_match(key).then_some(Some(*schema)),
            Self::Unsupported => Some(None),
        }
    }
}

#[derive(Default)]
pub(crate) struct Assertions {
    pub types: Vec<InstanceType>,
    pub enumeration: Option<Vec<Value>>,
    pub constant: Option<Value>,
    pub all_of: Vec<SchemaId>,
    pub any_of: Vec<SchemaId>,
    pub one_of: Vec<SchemaId>,
    pub not: Option<SchemaId>,
    pub if_schema: Option<SchemaId>,
    pub then_schema: Option<SchemaId>,
    pub else_schema: Option<SchemaId>,
    pub properties: Vec<(String, SchemaId)>,
    pub pattern_properties: Vec<PatternProperty>,
    pub additional_properties: Option<SchemaId>,
    pub required: Vec<String>,
    pub property_names: Option<SchemaId>,
    pub min_properties: Option<usize>,
    pub max_properties: Option<usize>,
    pub dependent_required: Vec<(String, Vec<String>)>,
    pub dependent_schemas: Vec<(String, SchemaId)>,
    pub unevaluated_properties: Option<SchemaId>,
    pub items: Option<Items>,
    pub prefix_items: Vec<SchemaId>,
    pub additional_items: Option<SchemaId>,
    pub contains: Option<SchemaId>,
    pub min_contains: Option<usize>,
    pub max_contains: Option<usize>,
    pub min_items: Option<usize>,
    pub max_items: Option<usize>,
    pub unique_items: bool,
    pub unevaluated_items: Option<SchemaId>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub pattern: Option<Regex>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub exclusive_minimum: Option<f64>,
    pub exclusive_maximum: Option<f64>,
    pub multiple_of: Option<f64>,
}

pub(super) fn compile_subtree(
    uri: &str,
    document: usize,
    root: Node<'_>,
    context: Context,
) -> Result<Cache, SchemaError> {
    // Syntax parsing enforces a nesting cap. Walk the schema tree iteratively
    // and leave ref edges unresolved so chain length cannot grow the stack.
    let mut cache = Cache::default();
    let mut pending = vec![(root, context)];
    while let Some((node, mut context)) = pending.pop() {
        let mut reader = Reader {
            uri,
            document,
            node,
            children: Vec::new(),
        };
        let boolean = node.boolean();
        if boolean.is_none() && node.kind() != NodeKind::Object {
            return Err(reader.error(node, "Expected a schema object or boolean"));
        }
        if let Some(dialect) = reader
            .string("$schema")?
            .as_deref()
            .and_then(Dialect::from_uri)
        {
            context.dialect = dialect;
        }
        let draft = context.dialect.draft();
        let reference = reader.string("$ref")?;
        let ref_overrides_siblings = draft == Draft::Draft7 && reference.is_some();
        if !ref_overrides_siblings {
            let mut id = reader.string("$id")?;
            if draft == Draft::Draft7 && id.is_none() {
                id = reader.string("id")?;
            }
            if let Some(id) = id {
                let absolute = resolve(&context.base, &id);
                register_resource(&mut cache, &absolute, node.id());
                context.base = Arc::from(absolute);
            }
            if let Some(anchor) = reader.string("$anchor")? {
                let base = split_fragment(&context.base).0;
                cache
                    .resources
                    .insert(format!("{base}#{anchor}"), node.id());
            }
        }

        let reference = reference.map(|reference| resolve(&context.base, &reference));
        reader.string("$comment")?;
        reader.schema_map("definitions")?;
        reader.schema_map("$defs")?;
        let annotations = reader.annotations()?;
        let assertions = if boolean.is_some() || ref_overrides_siblings {
            None
        } else {
            Some(Box::new(reader.assertions(context.dialect)?))
        };
        cache.schemas.insert(
            node.id(),
            Located {
                schema: Arc::new(Schema {
                    draft,
                    boolean,
                    reference,
                    annotations,
                    assertions,
                }),
                context: context.clone(),
            },
        );
        pending.extend(
            reader
                .children
                .into_iter()
                .rev()
                .map(|child| (child, context.clone())),
        );
    }
    Ok(cache)
}

fn register_resource(cache: &mut Cache, id: &str, node: usize) {
    let (base, fragment) = split_fragment(id);
    match fragment {
        None | Some("") => {
            cache.resources.insert(base.into(), node);
        }
        Some(fragment) => {
            if let Some(anchor) = decode_fragment(fragment) {
                cache.resources.insert(format!("{base}#{anchor}"), node);
            }
        }
    }
}

struct Reader<'a, 'd> {
    uri: &'a str,
    document: usize,
    node: Node<'d>,
    children: Vec<Node<'d>>,
}

impl<'d> Reader<'_, 'd> {
    fn annotations(&self) -> Result<Annotations, SchemaError> {
        Ok(Annotations {
            title: self
                .get("title")
                .and_then(|node| node.string().map(|title| title.into_owned())),
            description: self.string("description")?,
            markdown_description: self.string("markdownDescription")?,
            deprecated: self.boolean("deprecated")?,
            deprecation_message: self.string("deprecationMessage")?,
            enum_descriptions: self.strings("enumDescriptions")?,
            markdown_enum_descriptions: self.strings("markdownEnumDescriptions")?,
            do_not_suggest: self.boolean("doNotSuggest")?,
            default_value: self.get("default").and_then(|node| node.to_value()),
            examples: self.values("examples")?,
        })
    }

    fn assertions(&mut self, dialect: Dialect) -> Result<Assertions, SchemaError> {
        let mut assertions = Assertions {
            types: self.types()?,
            enumeration: self.values("enum")?,
            constant: self.get("const").and_then(|node| node.to_value()),
            all_of: self.schemas("allOf")?,
            any_of: self.schemas("anyOf")?,
            one_of: self.schemas("oneOf")?,
            not: self.schema("not")?,
            if_schema: self.schema("if")?,
            then_schema: self.schema("then")?,
            else_schema: self.schema("else")?,
            properties: self.schema_map("properties")?,
            pattern_properties: self
                .schema_map("patternProperties")?
                .into_iter()
                .map(|(pattern, schema)| match compile_regex(&pattern) {
                    Some(regex) => PatternProperty::Compiled { regex, schema },
                    None => PatternProperty::Unsupported,
                })
                .collect(),
            additional_properties: self.schema("additionalProperties")?,
            required: self.strings("required")?.unwrap_or_default(),
            property_names: self.schema("propertyNames")?,
            min_properties: self.count("minProperties")?,
            max_properties: self.count("maxProperties")?,
            contains: self.schema("contains")?,
            min_items: self.count("minItems")?,
            max_items: self.count("maxItems")?,
            unique_items: self.boolean("uniqueItems")?.unwrap_or(false),
            min_length: self.count("minLength")?,
            max_length: self.count("maxLength")?,
            pattern: self.string("pattern")?.as_deref().and_then(compile_regex),
            minimum: self.number("minimum")?,
            maximum: self.number("maximum")?,
            multiple_of: self.number("multipleOf")?,
            ..Assertions::default()
        };
        if assertions.multiple_of.is_some_and(|value| value <= 0.0) {
            return Err(self.error(
                self.get("multipleOf").unwrap(),
                "Expected a positive multipleOf",
            ));
        }
        assertions.exclusive_minimum =
            self.exclusive("exclusiveMinimum", assertions.minimum, dialect)?;
        assertions.exclusive_maximum =
            self.exclusive("exclusiveMaximum", assertions.maximum, dialect)?;
        if dialect.draft() == Draft::Draft2020 {
            assertions.prefix_items = self.schemas("prefixItems")?;
            assertions.items = self.schema("items")?.map(Items::Single);
            assertions.min_contains = self.count("minContains")?;
            assertions.max_contains = self.count("maxContains")?;
            assertions.unevaluated_items = self.schema("unevaluatedItems")?;
            assertions.unevaluated_properties = self.schema("unevaluatedProperties")?;
            assertions.dependent_schemas = self.schema_map("dependentSchemas")?;
            for (key, node) in self.members("dependentRequired")? {
                assertions
                    .dependent_required
                    .push((key, self.string_array("dependentRequired", node)?));
            }
        } else {
            assertions.items = self
                .get("items")
                .map(|node| {
                    if node.kind() == NodeKind::Array {
                        self.schema_array("items", node).map(Items::Tuple)
                    } else {
                        self.child(node).map(Items::Single)
                    }
                })
                .transpose()?;
            assertions.additional_items = self.schema("additionalItems")?;
            for (key, node) in self.members("dependencies")? {
                if node.kind() == NodeKind::Array {
                    assertions
                        .dependent_required
                        .push((key, self.string_array("dependencies", node)?));
                } else {
                    assertions.dependent_schemas.push((key, self.child(node)?));
                }
            }
        }
        Ok(assertions)
    }

    fn get(&self, keyword: &str) -> Option<Node<'d>> {
        self.node.get(keyword).map(|property| property.value())
    }

    fn error(&self, node: Node<'_>, message: impl Into<String>) -> SchemaError {
        SchemaError {
            uri: without_userinfo(self.uri).into_owned(),
            range: Some(node.range()),
            message: message.into(),
        }
    }

    fn read<T>(
        &self,
        keyword: &str,
        expected: &str,
        read: impl FnOnce(Node<'d>) -> Option<T>,
    ) -> Result<Option<T>, SchemaError> {
        self.get(keyword)
            .map(|node| {
                read(node)
                    .ok_or_else(|| self.error(node, format!("Expected {expected} for '{keyword}'")))
            })
            .transpose()
    }

    fn string(&self, keyword: &str) -> Result<Option<String>, SchemaError> {
        self.read(keyword, "a string", |node| {
            node.string().map(|s| s.into_owned())
        })
    }

    fn boolean(&self, keyword: &str) -> Result<Option<bool>, SchemaError> {
        self.read(keyword, "a boolean", |node| node.boolean())
    }

    fn number(&self, keyword: &str) -> Result<Option<f64>, SchemaError> {
        self.read(keyword, "a number", |node| node.number())
    }

    fn count(&self, keyword: &str) -> Result<Option<usize>, SchemaError> {
        self.read(keyword, "a non-negative integer", |node| {
            let number = node.number()?;
            (number >= 0.0 && number.fract() == 0.0).then_some(number as usize)
        })
    }

    fn exclusive(
        &self,
        keyword: &str,
        inclusive: Option<f64>,
        dialect: Dialect,
    ) -> Result<Option<f64>, SchemaError> {
        if matches!(dialect, Dialect::Legacy)
            && let Some(value) = self.get(keyword).and_then(|node| node.boolean())
        {
            return Ok(inclusive.filter(|_| value));
        }
        self.number(keyword)
    }

    fn types(&self) -> Result<Vec<InstanceType>, SchemaError> {
        let Some(node) = self.get("type") else {
            return Ok(Vec::new());
        };
        let instance_type = |node: Node<'_>| {
            let ty = match node.string().as_deref() {
                Some("object") => InstanceType::Object,
                Some("array") => InstanceType::Array,
                Some("string") => InstanceType::String,
                Some("number") => InstanceType::Number,
                Some("integer") => InstanceType::Integer,
                Some("boolean") => InstanceType::Boolean,
                Some("null") => InstanceType::Null,
                _ => return Err(self.error(node, "Expected a JSON Schema type")),
            };
            Ok(ty)
        };
        if node.kind() == NodeKind::Array {
            if node.items().len() == 0 {
                return Err(self.error(node, "Expected at least one JSON Schema type"));
            }
            node.items().map(instance_type).collect()
        } else {
            instance_type(node).map(|ty| vec![ty])
        }
    }

    fn array(
        &self,
        keyword: &str,
        node: Node<'d>,
    ) -> Result<impl Iterator<Item = Node<'d>> + use<'d>, SchemaError> {
        if node.kind() != NodeKind::Array {
            return Err(self.error(node, format!("Expected an array for '{keyword}'")));
        }
        Ok(node.items())
    }

    fn string_array(&self, keyword: &str, node: Node<'d>) -> Result<Vec<String>, SchemaError> {
        self.array(keyword, node)?
            .map(|item| {
                item.string()
                    .map(|s| s.into_owned())
                    .ok_or_else(|| self.error(item, format!("Expected a string in '{keyword}'")))
            })
            .collect()
    }

    fn strings(&self, keyword: &str) -> Result<Option<Vec<String>>, SchemaError> {
        self.get(keyword)
            .map(|node| self.string_array(keyword, node))
            .transpose()
    }

    fn values(&self, keyword: &str) -> Result<Option<Vec<Value>>, SchemaError> {
        self.read(keyword, "an array", |node| match node.to_value()? {
            Value::Array(values) => Some(values),
            _ => None,
        })
    }

    fn child(&mut self, node: Node<'d>) -> Result<SchemaId, SchemaError> {
        if !matches!(node.kind(), NodeKind::Object | NodeKind::Bool) {
            return Err(self.error(node, "Expected a schema object or boolean"));
        }
        self.children.push(node);
        Ok(SchemaId {
            document: self.document,
            node: node.id(),
        })
    }

    fn schema(&mut self, keyword: &str) -> Result<Option<SchemaId>, SchemaError> {
        self.get(keyword).map(|node| self.child(node)).transpose()
    }

    fn schema_array(
        &mut self,
        keyword: &str,
        node: Node<'d>,
    ) -> Result<Vec<SchemaId>, SchemaError> {
        self.array(keyword, node)?
            .map(|node| self.child(node))
            .collect()
    }

    fn schemas(&mut self, keyword: &str) -> Result<Vec<SchemaId>, SchemaError> {
        self.get(keyword)
            .map(|node| self.schema_array(keyword, node))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    fn members(&self, keyword: &str) -> Result<Vec<(String, Node<'d>)>, SchemaError> {
        let Some(node) = self.get(keyword) else {
            return Ok(Vec::new());
        };
        if node.kind() != NodeKind::Object {
            return Err(self.error(node, format!("Expected an object for '{keyword}'")));
        }
        let mut seen = HashSet::new();
        let mut members: Vec<_> = node
            .properties()
            .rev()
            .filter_map(|property| {
                let key = property.key().into_owned();
                seen.insert(key.clone()).then(|| (key, property.value()))
            })
            .collect();
        members.reverse();
        Ok(members)
    }

    fn schema_map(&mut self, keyword: &str) -> Result<Vec<(String, SchemaId)>, SchemaError> {
        self.members(keyword)?
            .into_iter()
            .map(|(key, node)| Ok((key, self.child(node)?)))
            .collect()
    }
}

// Bounds the input and the compiled program and DFA cache. regex uses a
// linear-time matcher for each compiled pattern, including untrusted input.
const MAX_PATTERN_BYTES: usize = 64 * 1024;
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

fn compile_regex(pattern: &str) -> Option<Regex> {
    if pattern.len() > MAX_PATTERN_BYTES {
        return None;
    }
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            translated.push(c);
            continue;
        }
        match chars.next() {
            Some('d') => translated.push_str("[0-9]"),
            Some('D') => translated.push_str("[^0-9]"),
            Some('w') => translated.push_str("[A-Za-z0-9_]"),
            Some('W') => translated.push_str("[^A-Za-z0-9_]"),
            Some(c) => {
                translated.push('\\');
                translated.push(c);
            }
            None => return None,
        }
    }
    RegexBuilder::new(&translated)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{MAX_PATTERN_BYTES, compile_regex};
    use crate::SchemaSet;

    #[test]
    fn regex_uses_search_ascii_word_and_digit_classes_and_size_bounds() {
        assert!(compile_regex(r"a[\d]\w").unwrap().is_match("za0_x"));
        assert!(!compile_regex(r"^\d$").unwrap().is_match("١"));
        assert!(!compile_regex(r"^[\w]$").unwrap().is_match("é"));
        assert!(compile_regex(r"^[\W\D]$").unwrap().is_match("é"));
        assert!(compile_regex(r"\\d").unwrap().is_match(r"\d"));
        assert!(compile_regex(&"a".repeat(MAX_PATTERN_BYTES + 1)).is_none());
        assert!(compile_regex("(?:abc){900000}").is_none());
    }

    #[test]
    fn unsupported_pattern_properties_cover_keys_without_a_subschema() {
        let mut set = SchemaSet::new();
        let id = set
            .add(
                "urn:patterns",
                r#"{
            "pattern":"(?!x)",
            "patternProperties":{"^(?![0-9]+$)[^.][\\s\\S]*$":false,"^x":true},
            "additionalProperties":false,
            "unevaluatedProperties":false,
            "$schema":"https://json-schema.org/draft/2020-12/schema"
        }"#,
            )
            .unwrap();
        let schema = set.schema(id).unwrap();
        let assertions = schema.assertions.as_ref().unwrap();
        let unsupported = &assertions.pattern_properties[0];
        let supported = &assertions.pattern_properties[1];
        assert!(assertions.pattern.is_none());
        assert!(assertions.additional_properties.is_some());
        assert!(assertions.unevaluated_properties.is_some());
        assert_eq!(unsupported.matching_schema("development"), Some(None));
        assert_eq!(unsupported.matching_schema("x"), Some(None));
        assert_eq!(supported.matching_schema("development"), None);
        assert!(supported.matching_schema("x").flatten().is_some());
    }
}
