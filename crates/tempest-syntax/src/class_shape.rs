//! Read class and interface declarations from a JavaScript or TypeScript syntax tree.
use crate::TreeSnapshot;
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClassKind {
    Class,
    AbstractClass,
    Interface,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameKind {
    Identifier,
    Private,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Name {
    pub text: String,
    pub range: Range<usize>,
    pub kind: NameKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypeParameter {
    pub name: Name,
    pub default: Option<Range<usize>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heritage {
    pub expression: Range<usize>,
    pub type_arguments: Vec<Range<usize>>,
    pub computed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberKind {
    Field,
    Constructor,
    Method,
    Getter,
    Setter,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub visibility: Option<Visibility>,
    pub is_static: bool,
    pub readonly: bool,
    pub is_abstract: bool,
    pub declare: bool,
    pub override_member: bool,
    pub accessor: bool,
    pub asynchronous: bool,
    pub generator: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parameter {
    pub range: Range<usize>,
    pub name: Option<Name>,
    pub annotation: Option<Range<usize>>,
    pub initializer: Option<Range<usize>>,
    pub optional: bool,
    pub rest: bool,
    pub modifiers: Modifiers,
    pub binding: Range<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Member {
    pub kind: MemberKind,
    pub name: Option<Name>,
    pub range: Range<usize>,
    /// The source signature, excluding the method body or property initializer.
    pub signature: Range<usize>,
    pub modifiers: Modifiers,
    pub optional: bool,
    pub annotation: Option<Range<usize>>,
    pub initializer: Option<Range<usize>>,
    pub type_parameters: Vec<TypeParameter>,
    pub parameters_range: Option<Range<usize>>,
    pub parameters: Vec<Parameter>,
    pub type_identifiers: Vec<Range<usize>>,
    pub body: Option<Range<usize>>,
    pub super_call: Option<Range<usize>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassShape {
    pub kind: ClassKind,
    pub name: Option<Name>,
    pub range: Range<usize>,
    pub body: Range<usize>,
    pub ambient: bool,
    pub type_parameters: Vec<TypeParameter>,
    pub extends: Vec<Heritage>,
    pub implements: Vec<Heritage>,
    /// Declaration order, including each overload separately before its implementation.
    pub members: Vec<Member>,
    /// Insertion points immediately inside the opening and closing braces.
    pub body_start: usize,
    pub body_end: usize,
}

impl ClassShape {
    pub fn constructor(&self) -> Option<&Member> {
        let mut constructors = self
            .members
            .iter()
            .filter(|member| member.kind == MemberKind::Constructor);
        let first = constructors.next()?;
        if first.body.is_some() {
            Some(first)
        } else {
            Some(
                constructors
                    .find(|member| member.body.is_some())
                    .unwrap_or(first),
            )
        }
    }
}

pub fn in_class_body(tree: &TreeSnapshot, byte: usize) -> bool {
    declaration_at(tree, byte).is_some_and(|node| {
        node.kind() != "interface_declaration"
            && node
                .child_by_field_name("body")
                .is_some_and(|body| body.start_byte() < byte && byte < body.end_byte())
    })
}

/// Read the innermost declaration at a byte, including its header and heritage.
pub fn class_at(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> Option<ClassShape> {
    let node = declaration_at(tree, byte)?;
    let body = node.child_by_field_name("body")?;
    let open = body
        .child(0)
        .filter(|child| child.kind() == "{" && !child.is_missing())?;
    let close = body
        .child(body.child_count().checked_sub(1)?)
        .filter(|child| child.kind() == "}" && !child.is_missing())?;
    let (extends, implements) = heritage(node);
    Some(ClassShape {
        kind: match node.kind() {
            "interface_declaration" => ClassKind::Interface,
            "abstract_class_declaration" => ClassKind::AbstractClass,
            _ => ClassKind::Class,
        },
        name: node
            .child_by_field_name("name")
            .and_then(|node| name(buffer, node)),
        range: node.byte_range(),
        body: body.byte_range(),
        ambient: std::iter::successors(Some(node), Node::parent)
            .any(|parent| parent.kind() == "ambient_declaration"),
        type_parameters: type_parameters(node, buffer),
        extends,
        implements,
        members: body
            .named_children(&mut body.walk())
            .filter(|child| !child.is_extra())
            .map(|child| member(child, buffer))
            .collect(),
        body_start: open.end_byte(),
        body_end: close.start_byte(),
    })
}

fn declaration_at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    let root = tree.0.root_node();
    if byte >= root.end_byte() {
        return None;
    }
    let node = root.named_descendant_for_byte_range(byte, byte + 1)?;
    std::iter::successors(Some(node), Node::parent).find(|node| {
        matches!(
            node.kind(),
            "class" | "class_declaration" | "abstract_class_declaration" | "interface_declaration"
        )
    })
}

fn name(buffer: &Buffer, node: Node<'_>) -> Option<Name> {
    let range = node.byte_range();
    let text = buffer.slice(range.clone()).ok()?.to_string();
    (!text.is_empty()).then_some(Name {
        text,
        range,
        kind: match node.kind() {
            "identifier" | "type_identifier" | "property_identifier" => NameKind::Identifier,
            "private_property_identifier" => NameKind::Private,
            _ => NameKind::Other,
        },
    })
}

fn content(node: Node<'_>) -> Option<Node<'_>> {
    node.named_children(&mut node.walk())
        .find(|child| !child.is_extra())
}

fn type_parameters(node: Node<'_>, buffer: &Buffer) -> Vec<TypeParameter> {
    let Some(list) = node.child_by_field_name("type_parameters") else {
        return Vec::new();
    };
    list.named_children(&mut list.walk())
        .filter_map(|parameter| {
            Some(TypeParameter {
                name: name(buffer, parameter.child_by_field_name("name")?)?,
                default: parameter
                    .child_by_field_name("value")
                    .and_then(content)
                    .map(|value| value.byte_range()),
            })
        })
        .collect()
}

fn heritage(node: Node<'_>) -> (Vec<Heritage>, Vec<Heritage>) {
    let mut extends = Vec::new();
    let mut implements = Vec::new();
    for clause in node.named_children(&mut node.walk()) {
        match clause.kind() {
            "extends_type_clause" => extends.extend(
                clause
                    .children_by_field_name("type", &mut clause.walk())
                    .map(type_heritage),
            ),
            "class_heritage" => {
                for base in clause
                    .named_children(&mut clause.walk())
                    .filter(|base| !base.is_extra())
                {
                    match base.kind() {
                        "implements_clause" => implements.extend(
                            base.named_children(&mut base.walk())
                                .filter(|part| !part.is_extra())
                                .map(type_heritage),
                        ),
                        "extends_clause" => {
                            if let Some(value) = base.child_by_field_name("value") {
                                extends.push(heritage_entry(
                                    value,
                                    base.child_by_field_name("type_arguments"),
                                ));
                            }
                        }
                        // JavaScript has an expression directly under class_heritage.
                        _ => extends.push(heritage_entry(base, None)),
                    }
                }
            }
            _ => {}
        }
    }
    (extends, implements)
}

fn type_heritage(node: Node<'_>) -> Heritage {
    if node.kind() == "generic_type" {
        return heritage_entry(
            node.child_by_field_name("name").unwrap_or(node),
            node.child_by_field_name("type_arguments"),
        );
    }
    heritage_entry(node, None)
}

fn heritage_entry(expression: Node<'_>, arguments: Option<Node<'_>>) -> Heritage {
    Heritage {
        expression: expression.byte_range(),
        type_arguments: arguments
            .map(|list| {
                list.named_children(&mut list.walk())
                    .filter(|node| !node.is_extra())
                    .map(|node| node.byte_range())
                    .collect()
            })
            .unwrap_or_default(),
        computed: !matches!(
            expression.kind(),
            "identifier" | "type_identifier" | "nested_type_identifier" | "member_expression"
        ),
    }
}

fn modifiers(node: Node<'_>, before: usize) -> Modifiers {
    let mut modifiers = Modifiers::default();
    for child in node
        .children(&mut node.walk())
        .take_while(|child| child.start_byte() < before)
    {
        let kind = if child.kind() == "accessibility_modifier" {
            child.child(0).map_or("", |token| token.kind())
        } else {
            child.kind()
        };
        match kind {
            "public" => modifiers.visibility = Some(Visibility::Public),
            "protected" => modifiers.visibility = Some(Visibility::Protected),
            "private" => modifiers.visibility = Some(Visibility::Private),
            "static" => modifiers.is_static = true,
            "readonly" => modifiers.readonly = true,
            "abstract" => modifiers.is_abstract = true,
            "declare" => modifiers.declare = true,
            "override_modifier" => modifiers.override_member = true,
            "accessor" => modifiers.accessor = true,
            "async" => modifiers.asynchronous = true,
            "*" => modifiers.generator = true,
            _ => {}
        }
    }
    modifiers
}

fn annotation(node: Node<'_>, field: &str) -> Option<Range<usize>> {
    let annotation = node.child_by_field_name(field)?;
    if annotation.kind() == "type_annotation" {
        return content(annotation).map(|node| node.byte_range());
    }
    // Predicate and asserts annotations include a leading colon token.
    annotation
        .child(1)
        .map(|first| first.start_byte()..annotation.end_byte())
}

pub(crate) fn parameter(node: Node<'_>, buffer: &Buffer) -> Parameter {
    let pattern = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("pattern"))
        .or_else(|| node.child_by_field_name("left"))
        .unwrap_or(node);
    let rest = pattern.kind() == "rest_pattern";
    let identifier = if rest {
        content(pattern)
    } else {
        Some(pattern)
    };
    Parameter {
        range: node.byte_range(),
        name: identifier
            .filter(|node| matches!(node.kind(), "identifier" | "this"))
            .and_then(|node| name(buffer, node)),
        annotation: annotation(node, "type"),
        initializer: node
            .child_by_field_name("value")
            .or_else(|| node.child_by_field_name("right"))
            .map(|value| value.byte_range()),
        optional: node.kind() == "optional_parameter",
        rest,
        modifiers: modifiers(node, pattern.start_byte()),
        binding: pattern.byte_range(),
    }
}

fn member(node: Node<'_>, buffer: &Buffer) -> Member {
    let property = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("property"));
    let name = property.and_then(|node| name(buffer, node));
    let before = property.map_or(node.end_byte(), |node| node.start_byte());
    let has_token = |kind: &str| {
        node.children(&mut node.walk())
            .any(|child| child.kind() == kind)
    };
    let modifiers = modifiers(node, before);
    let kind = match node.kind() {
        "public_field_definition" | "field_definition" | "property_signature" => MemberKind::Field,
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            if has_token("get") {
                MemberKind::Getter
            } else if has_token("set") {
                MemberKind::Setter
            } else if !modifiers.is_static
                && name.as_ref().is_some_and(|name| {
                    matches!(
                        name.text.as_str(),
                        "constructor" | "'constructor'" | "\"constructor\""
                    )
                })
            {
                MemberKind::Constructor
            } else {
                MemberKind::Method
            }
        }
        _ => MemberKind::Other,
    };
    let body = node.child_by_field_name("body");
    let value = node.child_by_field_name("value");
    let parameters = node.child_by_field_name("parameters");
    let start = node.start_byte();
    let end = node
        .next_sibling()
        .filter(|token| token.kind() == ";")
        .map_or(node.end_byte(), |token| token.end_byte());
    let signature_end = body
        .map(|body| body.start_byte())
        .or_else(|| {
            node.children(&mut node.walk())
                .find(|token| token.kind() == "=")
                .map(|token| token.start_byte())
        })
        .unwrap_or(end);
    Member {
        kind,
        name,
        range: start..end,
        signature: start..signature_end,
        modifiers,
        optional: has_token("?"),
        annotation: annotation(
            node,
            if kind == MemberKind::Field {
                "type"
            } else {
                "return_type"
            },
        ),
        initializer: value.map(|value| value.byte_range()),
        type_parameters: type_parameters(node, buffer),
        parameters_range: parameters.map(|node| node.byte_range()),
        parameters: parameters
            .map(|list| {
                list.named_children(&mut list.walk())
                    .filter(|child| !child.is_extra())
                    .map(|node| parameter(node, buffer))
                    .collect()
            })
            .unwrap_or_default(),
        type_identifiers: signature_types(node, signature_end),
        body: body.map(|body| body.byte_range()),
        super_call: (kind == MemberKind::Constructor)
            .then(|| body.and_then(super_call))
            .flatten(),
    }
}

fn signature_types(node: Node<'_>, end: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut cursor = node.walk();
    loop {
        let child = cursor.node();
        if child.kind() == "type_identifier" && child.end_byte() <= end {
            ranges.push(child.byte_range());
        }
        if child.start_byte() < end && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node() == node {
                return ranges;
            }
        }
    }
}

fn super_call(body: Node<'_>) -> Option<Range<usize>> {
    body.named_children(&mut body.walk())
        .filter(|child| child.kind() == "expression_statement")
        .filter_map(content)
        .find(|child| {
            child.kind() == "call_expression"
                && child
                    .child_by_field_name("function")
                    .is_some_and(|function| function.kind() == "super")
        })
        .map(|node| node.byte_range())
}

#[derive(Clone, Debug)]
pub struct FieldExpression {
    pub class: ClassShape,
    pub member: usize,
    pub expression: Range<usize>,
    pub occurrences: Vec<FieldOccurrence>,
    pub hover: Option<Name>,
    pub local: bool,
    pub constructor_shadows: bool,
    pub requires_current_method: bool,
}

#[derive(Clone, Debug)]
pub struct FieldOccurrence {
    pub range: Range<usize>,
    pub member: usize,
    pub jsx_child: bool,
    pub statement: Option<(Range<usize>, Range<usize>)>,
    pub statement_scoped_read: bool,
}

pub fn field_expression(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    selection: Range<usize>,
) -> Option<FieldExpression> {
    let mut range = selection;
    if !range.is_empty() {
        let text = buffer.slice(range.clone()).ok()?.to_string();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        range.start += text.len() - text.trim_start().len();
        range.end = range.start + trimmed.len();
    }
    let root = tree.0.root_node();
    if range.start >= root.end_byte() {
        return None;
    }
    let point = range.start..range.end.max(range.start + 1);
    let node = root.named_descendant_for_byte_range(point.start, point.end)?;
    let expression = std::iter::successors(Some(node), Node::parent)
        .take_while(|node| range.is_empty() || node.byte_range() == range)
        .find(|node| value_expression(*node))?;
    let class = class_at(tree, buffer, expression.start_byte())?;
    let member = expression_member(&class, expression)?;
    if class.ambient || class.kind == ClassKind::Interface {
        return None;
    }
    let range = expression.byte_range();
    let references = crate::scope::value_references(tree, buffer, class.range.clone(), true);
    let free = external_bindings(&references, &range).collect::<Vec<_>>();
    let local = free.iter().any(|id| {
        matches!(
            id.binding,
            crate::scope::Binding::Local | crate::scope::Binding::Parameter
        ) || (id.name == "arguments" && id.binding == crate::scope::Binding::Global)
    });
    let constructor_shadows = !local
        && !free.is_empty()
        && class.constructor().is_some_and(|constructor| {
            let Some(body) = &constructor.body else {
                return false;
            };
            let Some(method) = root
                .named_descendant_for_byte_range(body.start, body.end)
                .and_then(|block| block.parent())
            else {
                return false;
            };
            let names = crate::scope::function_parameter_bindings(method, buffer);
            let locals = crate::scope::function_body_bindings(method, buffer);
            free.iter()
                .any(|id| names.contains(&id.name) || locals.contains(&id.name))
        });
    let static_context = class.members[member].modifiers.is_static;
    let key = expression_tokens(expression, buffer);
    let mut occurrences = Vec::new();
    for (index, part) in class.members.iter().enumerate() {
        if (local && index != member) || part.modifiers.is_static != static_context {
            continue;
        }
        let Some(body) = part.body.as_ref().or(part.initializer.as_ref()) else {
            continue;
        };
        let Some(node) = root.named_descendant_for_byte_range(body.start, body.end) else {
            continue;
        };
        let mut cursor = node.walk();
        loop {
            let candidate = cursor.node();
            let valid = candidate.kind() == expression.kind()
                && value_expression(candidate)
                && expression_member(&class, candidate) == Some(index)
                && expression_tokens(candidate, buffer) == key
                && external_bindings(&references, &candidate.byte_range())
                    .map(|id| (&id.name, &id.declaration))
                    .eq(free.iter().map(|id| (&id.name, &id.declaration)));
            if valid {
                let statement = containing_statement(candidate, part);
                let statement_scoped_read = statement.as_ref().is_some_and(|(statement, _)| {
                    free.iter().any(|id| {
                        id.declaration
                            .as_ref()
                            .is_some_and(|name| within(statement, name))
                    })
                });
                occurrences.push(FieldOccurrence {
                    range: candidate.byte_range(),
                    member: index,
                    jsx_child: candidate
                        .parent()
                        .is_some_and(|parent| parent.kind() == "jsx_element"),
                    statement,
                    statement_scoped_read,
                });
            } else if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break;
                }
            }
            if cursor.node() == node {
                break;
            }
        }
    }
    let hover = match expression.kind() {
        "identifier" => name(buffer, expression),
        "member_expression" => expression
            .child_by_field_name("property")
            .and_then(|property| name(buffer, property)),
        _ => None,
    };
    Some(FieldExpression {
        class,
        member,
        expression: range,
        occurrences,
        hover,
        local,
        constructor_shadows,
        requires_current_method: requires_method(expression),
    })
}

fn external_bindings<'a>(
    references: &'a [crate::scope::FreeIdentifier],
    range: &Range<usize>,
) -> impl Iterator<Item = &'a crate::scope::FreeIdentifier> {
    let start = references.partition_point(|id| id.range.start < range.start);
    let end = start + references[start..].partition_point(|id| id.range.end <= range.end);
    let range = range.clone();
    references[start..end].iter().filter(move |id| {
        id.declaration
            .as_ref()
            .is_none_or(|name| !within(&range, name))
    })
}

fn within(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn expression_member(class: &ClassShape, expression: Node<'_>) -> Option<usize> {
    let range = expression.byte_range();
    let (index, member) = class.members.iter().enumerate().find(|(_, member)| {
        member.kind != MemberKind::Other
            && member
                .body
                .as_ref()
                .or(member.initializer.as_ref())
                .is_some_and(|body| within(body, &range))
    })?;
    if member.kind == MemberKind::Constructor
        && !class.extends.is_empty()
        && member
            .super_call
            .as_ref()
            .is_none_or(|call| range.start < call.end)
    {
        return None;
    }
    // These contexts have their own receiver or evaluation scope.
    for parent in std::iter::successors(expression.parent(), Node::parent) {
        if (parent.start_byte() == class.members[index].range.start
            && parent.end_byte() <= class.members[index].range.end)
            || parent.byte_range() == class.body
        {
            return Some(index);
        }
        if matches!(
            parent.kind(),
            "class"
                | "class_declaration"
                | "abstract_class_declaration"
                | "function_expression"
                | "function_declaration"
                | "arrow_function"
                | "generator_function"
                | "generator_function_declaration"
                | "method_definition"
        ) {
            return None;
        }
    }
    None
}

fn value_expression(node: Node<'_>) -> bool {
    if node.has_error()
        || !matches!(
            node.kind(),
            "identifier"
                | "number"
                | "string"
                | "template_string"
                | "regex"
                | "true"
                | "false"
                | "null"
                | "undefined"
                | "array"
                | "object"
                | "parenthesized_expression"
                | "binary_expression"
                | "ternary_expression"
                | "unary_expression"
                | "member_expression"
                | "subscript_expression"
                | "call_expression"
                | "new_expression"
                | "arrow_function"
                | "function_expression"
                | "await_expression"
                | "as_expression"
                | "satisfies_expression"
                | "non_null_expression"
                | "type_assertion"
                | "jsx_element"
                | "jsx_self_closing_element"
        )
    {
        return false;
    }
    let mut value = node;
    while let Some(parent) = value.parent() {
        let is = |field| parent.child_by_field_name(field) == Some(value);
        match parent.kind() {
            "member_expression" if is("property") => return false,
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                if is("name") =>
            {
                return false;
            }
            "variable_declarator" if is("name") => return false,
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement"
                if is("left") =>
            {
                return false;
            }
            "update_expression" if is("argument") => return false,
            "parenthesized_expression" | "as_expression" | "non_null_expression" => value = parent,
            "formal_parameters" | "required_parameter" | "optional_parameter" if !is("value") => {
                return false;
            }
            "type_annotation" | "type_arguments" | "array_pattern" | "object_pattern"
            | "rest_pattern" => return false,
            _ => break,
        }
    }
    true
}

fn expression_tokens(node: Node<'_>, buffer: &Buffer) -> Vec<(u16, String)> {
    let mut result = Vec::new();
    let mut cursor = node.walk();
    loop {
        let token = cursor.node();
        if cursor.goto_first_child() {
            continue;
        }
        if let Ok(text) = buffer.slice(token.byte_range()) {
            result.push((token.kind_id(), text.to_string()));
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return result;
            }
        }
    }
}

fn containing_statement(node: Node<'_>, member: &Member) -> Option<(Range<usize>, Range<usize>)> {
    let body = member.body.as_ref()?;
    std::iter::successors(Some(node), Node::parent).find_map(|child| {
        let block = child.parent()?;
        (block.kind() == "statement_block" && within(body, &block.byte_range()))
            .then(|| (child.byte_range(), block.byte_range()))
    })
}

fn requires_method(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    loop {
        if matches!(
            cursor.node().kind(),
            "await_expression" | "yield_expression" | "meta_property"
        ) {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
        }
    }
}

/// Type names and qualifier roots read by a copied method signature.
pub fn signature_type_references(tree: &TreeSnapshot, range: Range<usize>) -> Vec<Range<usize>> {
    let mut references = Vec::new();
    let Some(node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
    else {
        return references;
    };
    let mut nodes = vec![node];
    while let Some(node) = nodes.pop() {
        if within(&range, &node.byte_range()) && is_type_reference(node) {
            references.push(node.byte_range());
        }
        nodes.extend(node.named_children(&mut node.walk()).filter(|child| {
            child.start_byte() < range.end && range.start < child.end_byte() && !child.is_extra()
        }));
    }
    references
}

pub(crate) fn is_type_reference(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match node.kind() {
        "type_identifier" => {
            !matches!(
                parent.kind(),
                "nested_type_identifier" | "type_parameter" | "infer_type"
            ) || (parent.kind() != "infer_type" && parent.child_by_field_name("name") != Some(node))
        }
        "identifier" => {
            let mut child = node;
            for parent in std::iter::successors(Some(parent), Node::parent) {
                match parent.kind() {
                    "nested_type_identifier" => {
                        return parent.child_by_field_name("module") == Some(child);
                    }
                    "type_query" => return true,
                    "nested_identifier" | "member_expression"
                        if parent.child_by_field_name("object") == Some(child) =>
                    {
                        child = parent
                    }
                    _ => break,
                }
            }
            false
        }
        _ => false,
    }
}

pub fn type_identifiers_at(tree: &TreeSnapshot, range: Range<usize>) -> Vec<Range<usize>> {
    tree.0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
        .map(|node| signature_types(node, range.end))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn read(path: &str, source: &str, at: &str) -> ClassShape {
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path(path).unwrap(), &buffer).unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{source}");
        class_at(&syntax.snapshot(), &buffer, source.find(at).unwrap()).unwrap()
    }

    #[test]
    fn class_shape_keeps_modifiers_heritage_and_constructor_body() {
        let source = "abstract class Account<T, K = number> extends ledger.Base<T> implements Shape<K>, Closeable {
    private readonly _name: string = \"a\";
    static #count = 1;
    protected abstract read(value: T): K;
    constructor(id: K) { super(id); }
}";
        let shape = read("account.ts", source, "Account");
        assert_eq!(shape.kind, ClassKind::AbstractClass);
        assert_eq!(shape.name.as_ref().unwrap().text, "Account");
        assert_eq!(
            &source[shape.type_parameters[1].default.clone().unwrap()],
            "number"
        );
        let base = &shape.extends[0];
        assert_eq!(&source[base.expression.clone()], "ledger.Base");
        assert_eq!(&source[base.type_arguments[0].clone()], "T");
        assert!(!base.computed);
        assert_eq!(&source[shape.implements[0].expression.clone()], "Shape");
        assert_eq!(&source[shape.implements[0].type_arguments[0].clone()], "K");
        assert_eq!(&source[shape.implements[1].expression.clone()], "Closeable");
        assert_eq!(&source[shape.body_start - 1..shape.body_start], "{");
        assert_eq!(&source[shape.body_end..shape.body_end + 1], "}");
        let field = &shape.members[0];
        assert_eq!(field.kind, MemberKind::Field);
        assert_eq!(field.modifiers.visibility, Some(Visibility::Private));
        assert!(field.modifiers.readonly);
        assert_eq!(&source[field.annotation.clone().unwrap()], "string");
        assert_eq!(&source[field.initializer.clone().unwrap()], "\"a\"");
        assert!(shape.members[1].modifiers.is_static);
        assert_eq!(
            shape.members[1].name.as_ref().unwrap().kind,
            NameKind::Private
        );
        assert!(shape.members[2].modifiers.is_abstract);
        assert_eq!(
            shape.members[2].modifiers.visibility,
            Some(Visibility::Protected)
        );
        let constructor = shape.constructor().unwrap();
        assert_eq!(&source[constructor.body.clone().unwrap()], "{ super(id); }");
        assert_eq!(
            &source[constructor.super_call.clone().unwrap()],
            "super(id)"
        );
        assert_eq!(constructor.parameters[0].name.as_ref().unwrap().text, "id");
        assert_eq!(
            &source[constructor.parameters[0].annotation.clone().unwrap()],
            "K"
        );
    }

    #[test]
    fn class_shape_keeps_ambient_overloads_and_type_identifier_ranges() {
        let source = "declare class Repo<T = unknown> {
    protected read(input: T): T;
    protected read<U = T>(input: U, ...keys: T[]): U;
}";
        let shape = read("repo.d.ts", source, "read");
        assert!(shape.ambient);
        assert!(shape.constructor().is_none());
        let methods = &shape.members;
        assert_eq!(methods.len(), 2);
        assert!(
            methods
                .iter()
                .all(|member| member.kind == MemberKind::Method && member.body.is_none())
        );
        assert_eq!(
            &source[methods[1].signature.clone()],
            "protected read<U = T>(input: U, ...keys: T[]): U;"
        );
        assert!(methods[1].parameters[1].rest);
        assert_eq!(methods[1].parameters[1].name.as_ref().unwrap().text, "keys");
        assert_eq!(
            methods[1]
                .type_identifiers
                .iter()
                .map(|range| &source[range.clone()])
                .collect::<Vec<_>>(),
            ["U", "T", "U", "T", "U"]
        );
    }

    #[test]
    fn class_shape_reads_interface_fields_and_generic_bases() {
        let source = "interface Account<T> extends Base<T>, publicApi.Entry {
    readonly id?: T;
    read(id: T): boolean;
}";
        let shape = read("account.d.ts", source, "Account");
        assert_eq!(shape.kind, ClassKind::Interface);
        assert_eq!(&source[shape.extends[0].expression.clone()], "Base");
        assert_eq!(
            &source[shape.extends[1].expression.clone()],
            "publicApi.Entry"
        );
        assert!(shape.members[0].optional);
        assert!(shape.members[0].modifiers.readonly);
    }

    #[test]
    fn class_shape_prefers_a_constructor_implementation_and_reads_js_class_expressions() {
        let source = "class Account {
    constructor(name: string);
    constructor(name: string | number) {}
}";
        let shape = read("account.ts", source, "Account");
        assert_eq!(shape.members.len(), 2);
        assert!(shape.members[0].body.is_none());
        assert!(shape.constructor().unwrap().body.is_some());

        let source = "const Account = class extends mixin(Base) { #name; get name() { return this.#name; } };";
        let shape = read("account.js", source, "#name");
        assert!(shape.name.is_none());
        assert!(shape.extends[0].computed);
        assert_eq!(&source[shape.extends[0].expression.clone()], "mixin(Base)");
        assert_eq!(
            shape.members[0].name.as_ref().unwrap().kind,
            NameKind::Private
        );
        assert_eq!(shape.members[1].kind, MemberKind::Getter);
    }
}
