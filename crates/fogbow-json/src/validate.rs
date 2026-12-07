use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use crate::schema::{Assertions, InstanceType, Items, without_userinfo};
use crate::{
    Diagnostic, Document, Draft, Node, NodeKind, Property, SchemaId, SchemaSet, Severity, Value,
};

// An acyclic chain of references can be much deeper than the parsed tree.
const MAX_EVALUATION_DEPTH: usize = 128;
const MIN_EVALUATION_BUDGET: usize = 32_768;
const EVALUATIONS_PER_NODE: usize = 16;

/// Validates the recovered tree. An unresolved reference emits one info
/// diagnostic per target. All ranges are UTF-8 byte offsets.
pub fn validate(set: &SchemaSet, schema: SchemaId, document: &Document<'_>) -> Vec<Diagnostic> {
    let Some(root) = document.root() else {
        return Vec::new();
    };
    let mut evaluator = Evaluator {
        set,
        active: HashSet::new(),
        hit_depth_limit: false,
        // Ordinary schemas visit each node a few times. Budget for that
        // linear work while bounding repeated evaluation from schema fan-out.
        remaining: MIN_EVALUATION_BUDGET
            .max(document.node_count().saturating_mul(EVALUATIONS_PER_NODE)),
        exhausted: false,
        unresolved: BTreeSet::new(),
    };
    let mut result = evaluator.evaluate(schema, Instance::Value(root, None), 0);
    if evaluator.exhausted {
        return vec![Diagnostic {
            range: 0..0,
            severity: Severity::Warning,
            message: "schema too complex to validate".into(),
            keyword: None,
            schema_path: None,
        }];
    }
    if evaluator.hit_depth_limit {
        result.diagnostics.push(Diagnostic {
            range: 0..0,
            severity: Severity::Warning,
            message: "Schema validation depth limit reached".into(),
            keyword: None,
            schema_path: None,
        });
    }
    result.diagnostics.extend(
        evaluator
            .unresolved
            .into_iter()
            .map(|reference| Diagnostic {
                range: 0..0,
                severity: Severity::Info,
                message: format!("Unresolved schema reference {reference}"),
                keyword: Some("$ref"),
                schema_path: None,
            }),
    );
    result.diagnostics
}

#[derive(Clone, Copy)]
enum Instance<'d> {
    Value(Node<'d>, Option<Property<'d>>),
    Name(Property<'d>),
}

impl Instance<'_> {
    fn kind(self) -> NodeKind {
        match self {
            Self::Value(node, _) => node.kind(),
            Self::Name(_) => NodeKind::String,
        }
    }

    fn id(self) -> (usize, bool) {
        match self {
            Self::Value(node, _) => (node.id(), false),
            Self::Name(property) => (property.value().id(), true),
        }
    }

    fn range(self) -> Range<usize> {
        match self {
            Self::Value(node, _) => node.range(),
            Self::Name(property) => property.key_range(),
        }
    }

    fn comparable(self) -> Option<Comparable> {
        match self {
            Self::Value(node, _) => node.to_value().map(Comparable::from),
            Self::Name(property) => Some(Comparable::String(property.key().into_owned())),
        }
    }
}

#[derive(Default)]
struct Outcome {
    diagnostics: Vec<Diagnostic>,
    failed: bool,
    uses_pattern_fallback: bool,
    // Only locations directly under the instance being evaluated belong here.
    evaluated: HashSet<usize>,
}

impl Outcome {
    fn merge_child(&mut self, child: Self) {
        self.failed |= child.failed;
        self.uses_pattern_fallback |= child.uses_pattern_fallback;
        self.diagnostics.extend(child.diagnostics);
    }

    fn merge_same_instance(&mut self, mut branch: Self) {
        if !branch.failed {
            self.evaluated.extend(std::mem::take(&mut branch.evaluated));
        }
        self.merge_child(branch);
    }
}

#[derive(Clone, Copy)]
struct Frame<'d> {
    schema: SchemaId,
    draft: Draft,
    instance: Instance<'d>,
    depth: usize,
}

struct Evaluator<'s> {
    set: &'s SchemaSet,
    active: HashSet<(SchemaId, (usize, bool))>,
    hit_depth_limit: bool,
    remaining: usize,
    exhausted: bool,
    unresolved: BTreeSet<String>,
}

impl Evaluator<'_> {
    fn evaluate(&mut self, id: SchemaId, instance: Instance<'_>, depth: usize) -> Outcome {
        let mut result = Outcome::default();
        if self.remaining == 0 {
            self.exhausted = true;
            return result;
        }
        self.remaining -= 1;
        if matches!(instance.kind(), NodeKind::Missing | NodeKind::Error) {
            return result;
        }
        let key = (id, instance.id());
        if self.active.contains(&key) {
            return result;
        }
        if depth >= MAX_EVALUATION_DEPTH {
            self.hit_depth_limit = true;
            return result;
        }
        let Some(schema) = self.set.schema(id) else {
            return result;
        };
        self.active.insert(key);
        let frame = Frame {
            schema: id,
            draft: schema.draft,
            instance,
            depth,
        };
        if let Some(reference) = &schema.reference {
            if let Some(target) = self.set.lookup(reference) {
                result.merge_same_instance(self.branch(frame, target));
            } else {
                self.unresolved
                    .insert(without_userinfo(reference).into_owned());
            }
        }
        if schema.boolean == Some(false) {
            self.fail(
                &mut result,
                frame,
                None,
                instance.range(),
                "Value is disallowed",
            );
        }
        if let Some(assertions) = &schema.assertions {
            self.assertions(frame, assertions, &mut result);
        }
        if let Instance::Value(_, Some(property)) = instance
            && schema.annotations.deprecated == Some(true)
        {
            result.diagnostics.push(Diagnostic {
                range: property.key_range(),
                severity: Severity::Warning,
                message: schema
                    .annotations
                    .deprecation_message
                    .clone()
                    .unwrap_or_else(|| format!("Property {:?} is deprecated", property.key())),
                keyword: Some("deprecated"),
                schema_path: self.schema_path(id, Some("deprecated")),
            });
        }
        self.active.remove(&key);
        result
    }

    fn branch(&mut self, frame: Frame<'_>, schema: SchemaId) -> Outcome {
        self.evaluate(schema, frame.instance, frame.depth + 1)
    }

    fn assertions(&mut self, frame: Frame<'_>, a: &Assertions, result: &mut Outcome) {
        let instance = frame.instance;
        let number = match instance {
            Instance::Value(node, _) => node.number(),
            Instance::Name(_) => None,
        };
        let range = instance.range();
        if !a.types.is_empty()
            && !a
                .types
                .iter()
                .any(|ty| matches_type(*ty, instance.kind(), number))
        {
            self.fail(
                result,
                frame,
                Some("type"),
                range.clone(),
                "Unexpected value type",
            );
        }
        if (a.constant.is_some() || a.enumeration.is_some())
            && let Some(value) = instance.comparable()
        {
            if a.constant
                .as_ref()
                .is_some_and(|expected| Comparable::from(expected) != value)
            {
                self.fail(
                    result,
                    frame,
                    Some("const"),
                    range.clone(),
                    "Value does not match the required constant",
                );
            }
            if a.enumeration.as_ref().is_some_and(|values| {
                !values
                    .iter()
                    .any(|expected| Comparable::from(expected) == value)
            }) {
                self.fail(
                    result,
                    frame,
                    Some("enum"),
                    range.clone(),
                    "Value is not one of the allowed choices",
                );
            }
        }
        self.applicators(frame, a, result);

        match instance {
            Instance::Name(property) => self.string(frame, property.key().as_ref(), a, result),
            Instance::Value(node, _) => match node.kind() {
                NodeKind::Object => self.object(frame, node, a, result),
                NodeKind::Array => self.array(frame, node, a, result),
                NodeKind::String => self.string(frame, node.string().unwrap().as_ref(), a, result),
                NodeKind::Number => self.number(frame, number.unwrap(), a, result),
                _ => {}
            },
        }
    }

    fn applicators(&mut self, frame: Frame<'_>, a: &Assertions, result: &mut Outcome) {
        for &id in &a.all_of {
            result.merge_same_instance(self.branch(frame, id));
        }
        for (keyword, schemas) in [("anyOf", &a.any_of), ("oneOf", &a.one_of)] {
            if schemas.is_empty() {
                continue;
            }
            let exact = keyword == "oneOf";
            let mut matches = 0;
            let mut definite = 0;
            let range = frame.instance.range();
            let mut nested_errors = 0;
            let mut nested_range = range.clone();
            let mut accepted = Outcome::default();
            for &id in schemas {
                let branch = self.branch(frame, id);
                if branch.failed {
                    // When one alternative identifies a particular bad value,
                    // keep the single applicator diagnostic on that value.
                    let mut errors = branch
                        .diagnostics
                        .iter()
                        .filter(|d| d.severity == Severity::Error);
                    if let Some(error) = errors.next()
                        && errors.next().is_none()
                        && range.start <= error.range.start
                        && error.range.end <= range.end
                        && error.range != range
                    {
                        nested_errors += 1;
                        nested_range = error.range.clone();
                    }
                } else {
                    matches += 1;
                    definite += usize::from(!branch.uses_pattern_fallback);
                    accepted.merge_same_instance(branch);
                }
            }
            // An unsupported patternProperties entry covers keys without
            // proving its branch, so it cannot create a oneOf conflict.
            if matches == 0 || (exact && definite > 1) {
                let message = if exact {
                    "Value must match exactly one alternative"
                } else {
                    "Value must match at least one alternative"
                };
                self.fail(
                    result,
                    frame,
                    Some(keyword),
                    if matches == 0 && nested_errors == 1 {
                        nested_range
                    } else {
                        range
                    },
                    message,
                );
            } else {
                accepted.uses_pattern_fallback = if exact {
                    definite != matches
                } else {
                    definite == 0
                };
                result.merge_same_instance(accepted);
            }
        }
        if a.not.is_some_and(|id| !self.branch(frame, id).failed) {
            self.fail(
                result,
                frame,
                Some("not"),
                frame.instance.range(),
                "Value matches a forbidden schema",
            );
        }
        if let Some(id) = a.if_schema {
            let condition = self.branch(frame, id);
            let selected = if condition.failed {
                a.else_schema
            } else {
                result.evaluated.extend(condition.evaluated);
                a.then_schema
            };
            if let Some(id) = selected {
                result.merge_same_instance(self.branch(frame, id));
            }
        }
    }

    fn object(&mut self, frame: Frame<'_>, node: Node<'_>, a: &Assertions, result: &mut Outcome) {
        // Use the last complete occurrence of a key, as Node::get does.
        let mut keys = HashSet::new();
        let mut properties = Vec::new();
        for property in node.properties().rev().filter(Property::has_complete_name) {
            if keys.insert(property.key()) {
                properties.push(property);
            }
        }
        properties.reverse();
        let start = node.range().start;
        let opening = start..start + 1;
        self.count(
            frame,
            result,
            properties.len(),
            opening.clone(),
            ("minProperties", a.min_properties),
            ("maxProperties", a.max_properties),
        );
        for name in &a.required {
            if !keys.contains(name.as_str()) {
                self.fail(
                    result,
                    frame,
                    Some("required"),
                    opening.clone(),
                    format!("Missing required property {name:?}"),
                );
            }
        }
        for (trigger, required) in &a.dependent_required {
            if keys.contains(trigger.as_str()) {
                for name in required {
                    if !keys.contains(name.as_str()) {
                        self.fail(
                            result,
                            frame,
                            Some(if frame.draft == Draft::Draft7 {
                                "dependencies"
                            } else {
                                "dependentRequired"
                            }),
                            opening.clone(),
                            format!("Property {trigger:?} requires {name:?}"),
                        );
                    }
                }
            }
        }
        for (key, id) in &a.dependent_schemas {
            if keys.contains(key.as_str()) {
                result.merge_same_instance(self.branch(frame, *id));
            }
        }
        for &property in &properties {
            self.property(frame, property, a, result);
        }
        if let Some(id) = a.unevaluated_properties {
            for property in properties {
                if result.evaluated.insert(property.value().id()) {
                    self.extra_property(frame, result, property, id, "unevaluatedProperties");
                }
            }
        }
    }

    fn property(
        &mut self,
        frame: Frame<'_>,
        property: Property<'_>,
        a: &Assertions,
        result: &mut Outcome,
    ) {
        let name = property.key();
        let value = property.value();
        let instance = Instance::Value(value, Some(property));
        if let Some(id) = a.property_names
            && self
                .evaluate(id, Instance::Name(property), frame.depth + 1)
                .failed
        {
            self.fail(
                result,
                frame,
                Some("propertyNames"),
                property.key_range(),
                format!("Invalid property name {name:?}"),
            );
        }
        let mut covered = false;
        if let Some((_, id)) = a.properties.iter().find(|(key, _)| key == name.as_ref()) {
            covered = true;
            result.merge_child(self.evaluate(*id, instance, frame.depth + 1));
        }
        for pattern in &a.pattern_properties {
            if let Some(id) = pattern.matching_schema(&name) {
                covered = true;
                if let Some(id) = id {
                    result.merge_child(self.evaluate(id, instance, frame.depth + 1));
                } else {
                    result.uses_pattern_fallback = true;
                }
            }
        }
        if !covered && let Some(id) = a.additional_properties {
            covered = true;
            self.extra_property(frame, result, property, id, "additionalProperties");
        }
        if covered {
            result.evaluated.insert(value.id());
        }
    }

    fn extra_property(
        &mut self,
        frame: Frame<'_>,
        result: &mut Outcome,
        property: Property<'_>,
        id: SchemaId,
        keyword: &'static str,
    ) {
        let child = self.evaluate(
            id,
            Instance::Value(property.value(), Some(property)),
            frame.depth + 1,
        );
        if child.failed {
            self.fail(
                result,
                frame,
                Some(keyword),
                property.key_range(),
                format!("Property {:?} is not allowed here", property.key()),
            );
        } else {
            result.merge_child(child);
        }
    }

    fn array(&mut self, frame: Frame<'_>, node: Node<'_>, a: &Assertions, result: &mut Outcome) {
        let range = node.range();
        self.count(
            frame,
            result,
            node.items().len(),
            range.clone(),
            ("minItems", a.min_items),
            ("maxItems", a.max_items),
        );
        if a.unique_items {
            let mut seen = HashSet::new();
            if node
                .items()
                .filter_map(|item| Instance::Value(item, None).comparable())
                .any(|item| !seen.insert(item))
            {
                self.fail(
                    result,
                    frame,
                    Some("uniqueItems"),
                    range.clone(),
                    "Array items must be unique",
                );
            }
        }
        for (index, item) in node.items().enumerate() {
            let id = match &a.items {
                Some(Items::Single(id)) => Some(a.prefix_items.get(index).copied().unwrap_or(*id)),
                Some(Items::Tuple(tuple)) => tuple.get(index).copied().or(a.additional_items),
                None => a.prefix_items.get(index).copied(),
            };
            if let Some(id) = id {
                result.evaluated.insert(index);
                result.merge_child(self.evaluate(id, Instance::Value(item, None), frame.depth + 1));
            }
        }
        if let Some(id) = a.contains {
            self.contains(frame, node, a, id, result);
        }
        if let Some(id) = a.unevaluated_items {
            for (index, item) in node.items().enumerate() {
                if result.evaluated.insert(index) {
                    let child = self.evaluate(id, Instance::Value(item, None), frame.depth + 1);
                    if child.failed {
                        self.fail(
                            result,
                            frame,
                            Some("unevaluatedItems"),
                            item.range(),
                            "Array item is not allowed here",
                        );
                    } else {
                        result.merge_child(child);
                    }
                }
            }
        }
    }

    fn contains(
        &mut self,
        frame: Frame<'_>,
        node: Node<'_>,
        a: &Assertions,
        id: SchemaId,
        result: &mut Outcome,
    ) {
        let mut count = 0;
        let mut unknown = 0;
        let mut matches = Vec::new();
        for (index, item) in node.items().enumerate() {
            if matches!(item.kind(), NodeKind::Missing | NodeKind::Error) {
                unknown += 1;
                continue;
            }
            if !self
                .evaluate(id, Instance::Value(item, None), frame.depth + 1)
                .failed
            {
                count += 1;
                if frame.draft == Draft::Draft7 {
                    break;
                }
                matches.push(index);
            }
        }
        let min = a.min_contains.unwrap_or(1);
        if count + unknown < min {
            self.fail(
                result,
                frame,
                Some(if a.min_contains.is_some() {
                    "minContains"
                } else {
                    "contains"
                }),
                node.range(),
                format!("Array must contain at least {min} matching item(s)"),
            );
        } else if let Some(max) = a.max_contains
            && count > max
        {
            self.fail(
                result,
                frame,
                Some("maxContains"),
                node.range(),
                format!("Array must contain at most {max} matching item(s)"),
            );
        } else {
            result.evaluated.extend(matches);
        }
    }

    fn string(&self, frame: Frame<'_>, text: &str, a: &Assertions, result: &mut Outcome) {
        let range = frame.instance.range();
        self.count(
            frame,
            result,
            text.chars().count(),
            range.clone(),
            ("minLength", a.min_length),
            ("maxLength", a.max_length),
        );
        if a.pattern
            .as_ref()
            .is_some_and(|pattern| !pattern.is_match(text))
        {
            self.fail(
                result,
                frame,
                Some("pattern"),
                range,
                "String does not match the required pattern",
            );
        }
    }

    fn number(&self, frame: Frame<'_>, value: f64, a: &Assertions, result: &mut Outcome) {
        let range = frame.instance.range();
        for (keyword, limit, too_far) in [
            ("minimum", a.minimum, f64::lt as fn(&f64, &f64) -> bool),
            ("maximum", a.maximum, f64::gt),
            ("exclusiveMinimum", a.exclusive_minimum, f64::le),
            ("exclusiveMaximum", a.exclusive_maximum, f64::ge),
        ] {
            if let Some(limit) = limit
                && too_far(&value, &limit)
            {
                self.fail(
                    result,
                    frame,
                    Some(keyword),
                    range.clone(),
                    format!("Number does not satisfy {keyword} {limit}"),
                );
            }
        }
        if let Some(divisor) = a.multiple_of {
            let quotient = value / divisor;
            let tolerance = (f64::EPSILON * quotient.abs() * 2.0).min(1e-10);
            if !quotient.is_finite() || (quotient - quotient.round()).abs() > tolerance {
                self.fail(
                    result,
                    frame,
                    Some("multipleOf"),
                    range,
                    format!("Number must be a multiple of {divisor}"),
                );
            }
        }
    }

    fn count(
        &self,
        frame: Frame<'_>,
        result: &mut Outcome,
        count: usize,
        range: Range<usize>,
        (min_keyword, min): (&'static str, Option<usize>),
        (max_keyword, max): (&'static str, Option<usize>),
    ) {
        if let Some(min) = min
            && count < min
        {
            self.fail(
                result,
                frame,
                Some(min_keyword),
                range.clone(),
                format!("Expected at least {min}, got {count}"),
            );
        }
        if let Some(max) = max
            && count > max
        {
            self.fail(
                result,
                frame,
                Some(max_keyword),
                range,
                format!("Expected at most {max}, got {count}"),
            );
        }
    }

    fn fail(
        &self,
        result: &mut Outcome,
        frame: Frame<'_>,
        keyword: Option<&'static str>,
        range: Range<usize>,
        message: impl Into<String>,
    ) {
        result.failed = true;
        result.diagnostics.push(Diagnostic {
            range,
            severity: Severity::Error,
            message: message.into(),
            keyword,
            schema_path: self.schema_path(frame.schema, keyword),
        });
    }

    fn schema_path(&self, id: SchemaId, keyword: Option<&str>) -> Option<String> {
        let mut pointer = self.set.pointer(id)?;
        if let Some(keyword) = keyword {
            pointer.push('/');
            pointer.push_str(keyword);
        }
        Some(pointer)
    }
}

fn matches_type(ty: InstanceType, kind: NodeKind, number: Option<f64>) -> bool {
    match ty {
        InstanceType::Object => kind == NodeKind::Object,
        InstanceType::Array => kind == NodeKind::Array,
        InstanceType::String => kind == NodeKind::String,
        InstanceType::Number => kind == NodeKind::Number,
        InstanceType::Integer => number.is_some_and(|value| value.fract() == 0.0),
        InstanceType::Boolean => kind == NodeKind::Bool,
        InstanceType::Null => kind == NodeKind::Null,
    }
}

// Object equality is independent of key order. Normalizing number bits makes
// the same comparison usable for enum, const and the uniqueItems hash set.
#[derive(PartialEq, Eq, Hash)]
enum Comparable {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Array(Vec<Self>),
    Object(BTreeMap<String, Self>),
}

impl From<&Value> for Comparable {
    fn from(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Bool(*value),
            Value::Number(value) => Self::Number(if *value == 0.0 { 0 } else { value.to_bits() }),
            Value::String(value) => Self::String(value.clone()),
            Value::Array(items) => Self::Array(items.iter().map(Self::from).collect()),
            Value::Object(properties) => Self::Object(
                properties
                    .iter()
                    .map(|(key, value)| (key.clone(), Self::from(value)))
                    .collect(),
            ),
        }
    }
}

impl From<Value> for Comparable {
    fn from(value: Value) -> Self {
        Self::from(&value)
    }
}
