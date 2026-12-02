//! JSX selection boundaries, React bindings and component shapes.
use std::{fmt, ops::Range};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{
    TreeSnapshot,
    class_shape::{self, ClassKind, ClassShape, MemberKind, Parameter},
    scope::{self, Binding, FreeIdentifier, ReactReadKind},
};

mod conversion;
pub use conversion::{ClassConversion, to_class, to_function};

mod module_bindings;
pub use module_bindings::{Import, ModuleBinding, module_bindings, moved_import_removals};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal(pub String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse(reason: impl Into<String>) -> Refusal {
    Refusal(reason.into())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JsxSelection {
    pub range: Range<usize>,
    pub fragment_needed: bool,
    pub key: Option<Range<usize>>,
}

pub fn jsx_selection(tree: &TreeSnapshot, range: Range<usize>) -> Result<JsxSelection, Refusal> {
    let invalid =
        || refuse("Select a complete JSX element, fragment, or sequence of JSX children.");
    let root = tree.0.root_node();
    if range.is_empty() || range.end > root.end_byte() {
        return Err(invalid());
    }
    let node = root
        .named_descendant_for_byte_range(range.start, range.end)
        .ok_or_else(invalid)?;
    let mut element = None;
    if jsx_element(node) && node.byte_range() == range && !node.has_error() {
        element = Some(node);
    } else {
        let parent = std::iter::successors(Some(node), Node::parent)
            .find(|parent| {
                parent
                    .child_by_field_name("open_tag")
                    .zip(parent.child_by_field_name("close_tag"))
                    .is_some_and(|(open, close)| {
                        !open.is_missing()
                            && !close.is_missing()
                            && open.end_byte() <= range.start
                            && range.end <= close.start_byte()
                    })
            })
            .ok_or_else(invalid)?;
        let mut children = parent
            .named_children(&mut parent.walk())
            .filter(|child| child.start_byte() < range.end && range.start < child.end_byte())
            .collect::<Vec<_>>();
        if children
            .first()
            .is_none_or(|first| first.start_byte() != range.start)
            || children
                .last()
                .is_none_or(|last| last.end_byte() != range.end)
            || children.iter().any(|child| child.has_error())
        {
            return Err(invalid());
        }
        if children.len() == 1 && jsx_element(children[0]) {
            element = children.pop();
        }
    }
    Ok(JsxSelection {
        range,
        fragment_needed: element.is_none(),
        key: None,
    })
}

fn jsx_element(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "jsx_element" | "jsx_self_closing_element" | "jsx_fragment"
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Capture {
    pub name: String,
    pub expression: Range<usize>,
    pub hover: Range<usize>,
    pub rewrites: Vec<Range<usize>>,
    pub shorthand: bool,
    pub tag: bool,
    pub member: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Extraction {
    pub selection: JsxSelection,
    pub insert_before: usize,
    pub enclosing: Range<usize>,
    pub captures: Vec<Capture>,
    pub dependencies: Vec<FreeIdentifier>,
}

pub fn extraction(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
) -> Result<Extraction, Vec<Refusal>> {
    let mut selection = jsx_selection(tree, range).map_err(|reason| vec![reason])?;
    let root = tree.0.root_node();
    let selected = root
        .named_descendant_for_byte_range(selection.range.start, selection.range.end)
        .expect("validated JSX range");
    let statement = module_statement(selected);
    let component = declaration(statement);
    let class = matches!(component.kind(), "class" | "class_declaration")
        .then(|| class_shape::class_at(tree, buffer, component.start_byte()))
        .flatten();
    if class.is_none() && !scope::function(component) {
        return Err(vec![refuse(
            "Select JSX inside a function or class component.",
        )]);
    }
    let props = first_parameter(component).filter(|node| text(buffer, *node) == "props");
    if !selection.fragment_needed && selected.byte_range() == selection.range {
        let tag = selected.child_by_field_name("open_tag").unwrap_or(selected);
        selection.key = tag
            .children_by_field_name("attribute", &mut tag.walk())
            .find(|attribute| {
                attribute.kind() == "jsx_attribute"
                    && attribute
                        .named_child(0)
                        .is_some_and(|name| text(buffer, name) == "key")
            })
            .map(|node| node.byte_range());
    }
    let references = scope::free_identifiers(tree, buffer, selection.range.clone());
    let reads = scope::react_reads(
        tree,
        buffer,
        &selection.range,
        props.as_ref().map(Node::byte_range).as_ref(),
        &references,
        |_, _| false,
    );
    let in_key = |range: &Range<usize>| {
        selection
            .key
            .as_ref()
            .is_some_and(|key| contains(key, range))
    };
    if let Some(method) = conversion::descendants(selected).find(|node| {
        matches!(node.kind(), "member_expression" | "subscript_expression")
            && contains(&selection.range, &node.byte_range())
            && !in_key(&node.byte_range())
            && is_call_receiver(*node)
            && node
                .child_by_field_name("object")
                .is_some_and(|receiver| is_props_or_state(receiver, buffer, props, &references))
    }) {
        return Err(vec![refuse(format!(
            "Extracting this call would remove the receiver of {}.",
            text(buffer, method)
        ))]);
    }
    let mut refusals = Vec::new();
    let mut captures = Vec::new();
    let mut dependencies = Vec::new();
    for read in &reads {
        let name = slice(buffer, read.name.clone());
        if read.kind == ReactReadKind::Hook {
            refusals.push(refuse(format!("The selection calls the hook {name}.")));
            continue;
        }
        if in_key(&read.range) {
            continue;
        }
        let node = root
            .named_descendant_for_byte_range(read.range.start, read.range.end)
            .expect("read is in the tree");
        let valid_this = class.as_ref().is_some_and(|class| {
            let receiver = std::iter::successors(node.parent(), Node::parent)
                .find(|outer| scope::function(*outer) && outer.kind() != "arrow_function");
            class.members.iter().any(|member| {
                !member.modifiers.is_static
                    && match receiver {
                        Some(outer) => {
                            outer.kind() == "method_definition"
                                && outer
                                    .child_by_field_name("body")
                                    .as_ref()
                                    .map(Node::byte_range)
                                    == member.body
                                && member.body.is_some()
                        }
                        None => member
                            .initializer
                            .as_ref()
                            .is_some_and(|range| contains(range, &read.range)),
                    }
            })
        });
        let reason = if writes_value(node) {
            Some(format!(
                "The selection writes to {name}, which cannot be extracted as a prop."
            ))
        } else if read.from_this && !valid_this {
            Some("The selection uses this outside the component's instance scope.".into())
        } else {
            match read.kind {
                ReactReadKind::This => Some("The selection uses this directly.".into()),
                ReactReadKind::Super => Some("The selection uses super.".into()),
                ReactReadKind::ThisMember
                    if !class.as_ref().is_some_and(|class| {
                        class.members.iter().any(|member| {
                            member.kind == MemberKind::Field
                                && !member.modifiers.is_static
                                && member.name.as_ref().is_some_and(|field| field.text == name)
                                && member.initializer.as_ref().is_some_and(|range| {
                                    root.named_descendant_for_byte_range(range.start, range.end)
                                        .is_some_and(|value| value.kind() == "arrow_function")
                                })
                        })
                    }) =>
                {
                    Some(format!(
                        "Cannot pass this.{name}. Only arrow-property handlers can be extracted."
                    ))
                }
                _ => None,
            }
        };
        if let Some(reason) = reason {
            refusals.push(refuse(reason));
        } else {
            captures.push(capture(node, name, read.name.clone(), true));
        }
    }
    for reference in references {
        if in_key(&reference.range)
            || reads.iter().any(|read| {
                read.kind != ReactReadKind::Hook && contains(&read.range, &reference.range)
            })
        {
            continue;
        }
        match reference.binding {
            Binding::Local | Binding::Parameter => {
                let node = root
                    .named_descendant_for_byte_range(reference.range.start, reference.range.end)
                    .expect("reference is in the tree");
                if writes_value(node) {
                    refusals.push(refuse(format!(
                        "The selection writes to {}, which cannot be extracted as a prop.",
                        reference.name
                    )));
                } else {
                    captures.push(capture(node, reference.name, reference.range, false));
                }
            }
            Binding::Module | Binding::Import | Binding::Global => dependencies.push(reference),
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    captures.sort_by_key(|capture| capture.expression.start);
    Ok(Extraction {
        selection,
        insert_before: insertion_before(statement, buffer),
        enclosing: statement.byte_range(),
        captures,
        dependencies,
    })
}

fn is_props_or_state(
    mut receiver: Node<'_>,
    buffer: &Buffer,
    props: Option<Node<'_>>,
    references: &[FreeIdentifier],
) -> bool {
    while matches!(
        receiver.kind(),
        "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
    ) {
        let Some(value) = receiver
            .named_children(&mut receiver.walk())
            .find(|node| !node.is_extra())
        else {
            return false;
        };
        receiver = value;
    }
    if receiver.kind() == "identifier" {
        return props.is_some_and(|props| {
            references.iter().any(|reference| {
                reference.range == receiver.byte_range()
                    && reference.declaration.as_ref() == Some(&props.byte_range())
            })
        });
    }
    receiver
        .child_by_field_name("object")
        .is_some_and(|object| object.kind() == "this")
        && receiver
            .child_by_field_name("property")
            .or_else(|| {
                receiver
                    .child_by_field_name("index")
                    .filter(|index| index.kind() == "string")
            })
            .is_some_and(|property| {
                matches!(
                    text(buffer, property).trim_matches(['"', '\'']),
                    "props" | "state"
                )
            })
}

fn is_call_receiver(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "parenthesized_expression"
            | "instantiation_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression" => node = parent,
            _ => {
                return parent.kind() == "call_expression"
                    && parent.child_by_field_name("function") == Some(node);
            }
        }
    }
    false
}

/// How a TypeScript reference uses the function component.
pub enum ComponentUse {
    JsxOrModuleBinding,
    DirectCall,
    Value,
}

pub fn component_use(tree: &TreeSnapshot, range: Range<usize>) -> Option<ComponentUse> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)?;
    if node.byte_range() != range
        || !matches!(
            node.kind(),
            "identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "type_identifier"
                | "string"
        )
    {
        return None;
    }
    let mut wrapped = false;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "import_specifier"
            | "import_clause"
            | "namespace_import"
            | "import_require_clause"
            | "export_specifier"
            | "namespace_export" => {
                return Some(ComponentUse::JsxOrModuleBinding);
            }
            "export_statement"
                if parent.child_by_field_name("value") == Some(node)
                    && !wrapped
                    && parent
                        .children(&mut parent.walk())
                        .any(|node| node.kind() == "default") =>
            {
                return Some(ComponentUse::JsxOrModuleBinding);
            }
            "member_expression" | "subscript_expression"
                if parent.child_by_field_name("property") == Some(node)
                    || parent.child_by_field_name("index") == Some(node) =>
            {
                node = parent;
            }
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                if !wrapped && parent.child_by_field_name("name") == Some(node) =>
            {
                return Some(ComponentUse::JsxOrModuleBinding);
            }
            "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
                if parent
                    .named_children(&mut parent.walk())
                    .find(|node| !node.is_extra())
                    == Some(node) =>
            {
                wrapped = true;
                node = parent;
            }
            "call_expression" if parent.child_by_field_name("function") == Some(node) => {
                return Some(ComponentUse::DirectCall);
            }
            _ => return Some(ComponentUse::Value),
        }
    }
    Some(ComponentUse::Value)
}

fn writes_value(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "parenthesized_expression" | "array_pattern" | "object_pattern" | "pair_pattern" => {
                node = parent;
            }
            "update_expression" => return parent.child_by_field_name("argument") == Some(node),
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                return parent.child_by_field_name("left") == Some(node);
            }
            _ => break,
        }
    }
    false
}

fn capture(node: Node<'_>, name: String, hover: Range<usize>, member: bool) -> Capture {
    let mut tag_name = node;
    while let Some(parent) = tag_name
        .parent()
        .filter(|parent| parent.kind() == "member_expression")
    {
        tag_name = parent;
    }
    let expression = node.byte_range();
    let mut rewrites = vec![expression.clone()];
    let tag = tag_name.parent().is_some_and(|tag| {
        matches!(
            tag.kind(),
            "jsx_opening_element" | "jsx_self_closing_element"
        ) && tag.child_by_field_name("name") == Some(tag_name)
            && {
                if let Some(closing) = tag
                    .parent()
                    .and_then(|element| element.child_by_field_name("close_tag"))
                    .and_then(|closing| closing.child_by_field_name("name"))
                {
                    let start = closing.start_byte() + node.start_byte() - tag_name.start_byte();
                    rewrites.push(start..start + expression.len());
                }
                true
            }
    });
    Capture {
        name,
        expression,
        hover,
        rewrites,
        shorthand: node.kind() == "shorthand_property_identifier",
        tag: tag && tag_name == node,
        member,
    }
}

#[derive(Debug)]
pub struct ClassComponent {
    pub declaration: Range<usize>,
    pub shape: ClassShape,
    pub render: Range<usize>,
    pub state: Option<Range<usize>>,
}

pub fn class_component(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Result<ClassComponent, Vec<Refusal>> {
    let node = node_at(tree, byte).ok_or_else(|| vec![refuse("Select a class component.")])?;
    let statement = module_statement(node);
    let class = declaration(statement);
    let shape = class_shape::class_at(tree, buffer, class.start_byte())
        .filter(|shape| shape.kind == ClassKind::Class)
        .ok_or_else(|| vec![refuse("Select a class component.")])?;
    let mut reasons = Vec::new();
    if !matches!(shape.extends.as_slice(), [base] if is_react_base(tree, buffer, &base.expression))
    {
        reasons.push(refuse(
            "The class must extend Component or React.Component through an import from react.",
        ));
    }
    if class.has_error() || !shape.implements.is_empty() || shape.ambient {
        reasons.push(refuse(
            "Incomplete, ambient or implementing classes cannot be converted.",
        ));
    }
    let mut render = None;
    let mut state = None;
    let mut names = std::collections::HashSet::new();
    for member in &shape.members {
        let name = member.name.as_ref().map_or("", |name| name.text.as_str());
        let modifiers = &member.modifiers;
        if member.optional
            || modifiers
                .visibility
                .is_some_and(|visibility| visibility != class_shape::Visibility::Public)
            || modifiers.is_abstract
            || modifiers.declare
            || modifiers.readonly
            || modifiers.accessor
            || modifiers.asynchronous
            || modifiers.generator
            || !member.type_parameters.is_empty()
            || member
                .name
                .as_ref()
                .is_some_and(|name| name.kind != class_shape::NameKind::Identifier)
        {
            reasons.push(refuse(format!(
                "The class member {name} has an unsupported signature."
            )));
        }
        if !name.is_empty() && !names.insert(name) {
            reasons.push(refuse(format!("The class declares {name} more than once.")));
        }
        let root = tree.0.root_node();
        let initializer = member
            .initializer
            .as_ref()
            .and_then(|range| root.named_descendant_for_byte_range(range.start, range.end));
        match (member.kind, name, member.modifiers.is_static) {
            (MemberKind::Method, "render", false)
                if member.parameters.is_empty() && member.body.is_some() =>
            {
                render = member.body.clone();
            }
            (MemberKind::Field, "state", false) if initializer.is_some_and(literal_state) => {
                if state.is_some() {
                    reasons.push(refuse("The class initializes state more than once."));
                }
                state = member.initializer.clone();
            }
            (MemberKind::Field, "propTypes", true) if initializer.is_some() => {}
            (MemberKind::Method, "componentDidMount" | "componentWillUnmount", false)
                if member.parameters.is_empty() && member.body.is_some() => {}
            (
                _,
                "componentDidMount"
                | "componentWillUnmount"
                | "componentDidUpdate"
                | "componentWillUpdate"
                | "componentWillMount"
                | "componentWillReceiveProps"
                | "UNSAFE_componentWillUpdate"
                | "UNSAFE_componentWillMount"
                | "UNSAFE_componentWillReceiveProps"
                | "shouldComponentUpdate"
                | "getSnapshotBeforeUpdate"
                | "getDerivedStateFromProps"
                | "getDerivedStateFromError"
                | "componentDidCatch",
                _,
            ) => {
                reasons.push(refuse(format!(
                    "The lifecycle method {name} cannot be converted."
                )));
            }
            (MemberKind::Constructor, _, false) => {
                let valid_parameter = matches!(member.parameters.as_slice(), [parameter]
                    if parameter.name.as_ref().is_some_and(|name| name.text == "props")
                        && !parameter.rest && !parameter.optional && parameter.initializer.is_none()
                        && parameter.modifiers == class_shape::Modifiers::default());
                let assignment = member
                    .body
                    .as_ref()
                    .filter(|_| valid_parameter)
                    .and_then(|range| root.named_descendant_for_byte_range(range.start, range.end))
                    .and_then(|body| constructor_state(body, buffer));
                match assignment {
                    Some(range) if state.is_none() => state = Some(range),
                    Some(_) => reasons.push(refuse("The class initializes state more than once.")),
                    None => reasons.push(refuse(
                        "The constructor must call super(props) and assign object-literal state.",
                    )),
                }
            }
            (MemberKind::Field, _, false)
                if !matches!(
                    name,
                    "props" | "state" | "context" | "refs" | "setState" | "forceUpdate"
                ) && initializer.is_some_and(|node| node.kind() == "arrow_function") => {}
            _ => reasons.push(refuse(format!(
                "The class member {name} cannot be converted."
            ))),
        }
    }
    if render.is_none() {
        reasons.push(refuse("The class must have a parameterless render method."));
    }
    let mut nodes = vec![class];
    while let Some(node) = nodes.pop() {
        if node.kind() == "super"
            && !shape
                .constructor()
                .and_then(|member| member.super_call.as_ref())
                .is_some_and(|range| contains(range, &node.byte_range()))
        {
            reasons.push(refuse("The class uses super outside super(props)."));
        }
        if node.kind() == "decorator" {
            reasons.push(refuse("The class uses a decorator."));
        }
        if node.kind() == "this" && !convertible_this(node, buffer, &shape) {
            let reason = if node
                .parent()
                .and_then(|member| member.child_by_field_name("property"))
                .is_some_and(|property| text(buffer, property) == "setState")
            {
                "The class uses this.setState without one object-literal update and no callback."
            } else {
                "The class uses this in a way that cannot be converted."
            };
            reasons.push(refuse(reason));
        }
        nodes.extend(
            node.named_children(&mut node.walk())
                .filter(|node| !node.is_extra()),
        );
    }
    reasons.dedup();
    if !reasons.is_empty() {
        return Err(reasons);
    }
    Ok(ClassComponent {
        declaration: statement.byte_range(),
        shape,
        render: render.expect("validated render"),
        state,
    })
}

fn is_react_base(tree: &TreeSnapshot, buffer: &Buffer, range: &Range<usize>) -> bool {
    let Some(node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
    else {
        return false;
    };
    let (binding, named) = match node.kind() {
        "identifier" if text(buffer, node) == "Component" => (node, true),
        "member_expression"
            if node
                .child_by_field_name("property")
                .is_some_and(|name| text(buffer, name) == "Component")
                && node.child_by_field_name("optional_chain").is_none() =>
        {
            let Some(object) = node.child_by_field_name("object") else {
                return false;
            };
            if object.kind() != "identifier" || text(buffer, object) != "React" {
                return false;
            }
            (object, false)
        }
        _ => return false,
    };
    let imports = module_bindings(tree, buffer);
    scope::free_identifiers(tree, buffer, binding.byte_range())
        .first()
        .and_then(|reference| module_bindings::react_value_import(&imports, reference))
        .is_some_and(|import| {
            if named {
                import.imported.as_deref() == Some("Component")
            } else {
                matches!(import.imported.as_deref(), None | Some("default"))
            }
        })
}

fn literal_state(node: Node<'_>) -> bool {
    node.kind() == "object"
        && node
            .named_children(&mut node.walk())
            .filter(|node| !node.is_extra())
            .all(|property| {
                property.kind() == "shorthand_property_identifier"
                    || (property.kind() == "pair"
                        && property.child_by_field_name("key").is_some_and(|key| {
                            matches!(key.kind(), "property_identifier" | "string" | "number")
                        }))
            })
}

fn constructor_state(body: Node<'_>, buffer: &Buffer) -> Option<Range<usize>> {
    let mut cursor = body.walk();
    let mut statements = body
        .named_children(&mut cursor)
        .filter(|node| !node.is_extra());
    let first = statements
        .next()
        .filter(|node| node.kind() == "expression_statement")?;
    let super_call = first.named_child(0)?;
    let arguments = super_call.child_by_field_name("arguments")?;
    if super_call.child_by_field_name("function")?.kind() != "super"
        || arguments.named_child_count() != 1
        || text(buffer, arguments.named_child(0)?) != "props"
    {
        return None;
    }
    let second = statements
        .next()
        .filter(|node| node.kind() == "expression_statement")?;
    let assignment = second.named_child(0)?;
    let value = assignment.child_by_field_name("right")?;
    (assignment.kind() == "assignment_expression"
        && text(buffer, assignment.child_by_field_name("left")?) == "this.state"
        && literal_state(value)
        && statements.next().is_none())
    .then(|| value.byte_range())
}

fn convertible_this(node: Node<'_>, buffer: &Buffer, shape: &ClassShape) -> bool {
    let Some(member) = node
        .parent()
        .filter(|node| node.kind() == "member_expression")
    else {
        return false;
    };
    if std::iter::successors(member.parent(), Node::parent)
        .find(|node| scope::function(*node) && node.kind() != "arrow_function")
        .is_some_and(|node| {
            node.kind() != "method_definition"
                || node
                    .parent()
                    .is_none_or(|parent| parent.byte_range() != shape.body)
        })
    {
        return false;
    }
    let Some(property) = member.child_by_field_name("property") else {
        return false;
    };
    match text(buffer, property).as_str() {
        "props" | "state" => true,
        "setState" => member.parent().is_some_and(|call| {
            call.kind() == "call_expression"
                && call.child_by_field_name("function") == Some(member)
                && call.child_by_field_name("arguments").is_some_and(|arguments| {
                    let args = arguments.named_children(&mut arguments.walk())
                        .filter(|node| !node.is_extra()).collect::<Vec<_>>();
                    matches!(args.as_slice(), [arg] if literal_state(*arg) && arg.named_children(&mut arg.walk()).any(|node| !node.is_extra()))
                })
        }),
        name => shape.members.iter().any(|candidate| {
            candidate.kind == MemberKind::Field
                && !candidate.modifiers.is_static
                && candidate.name.as_ref().is_some_and(|property| property.text == name)
        }),
    }
}

#[derive(Debug)]
pub struct FunctionComponent {
    pub declaration: Range<usize>,
    pub name: Option<Range<usize>>,
    pub parameters: Vec<Parameter>,
    pub body: Range<usize>,
    pub expression_body: bool,
}

pub fn function_component(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Result<FunctionComponent, Vec<Refusal>> {
    let no_component = || vec![refuse("Select a function component that renders JSX.")];
    let node = node_at(tree, byte).ok_or_else(no_component)?;
    let statement = module_statement(node);
    let function = declaration(statement);
    let body = function
        .child_by_field_name("body")
        .ok_or_else(no_component)?;
    if !scope::function(function) || !crate::top_level::contains_jsx(tree, body.byte_range()) {
        return Err(no_component());
    }
    let range = function.byte_range();
    let module = module_bindings(tree, buffer);
    let import_references = scope::free_identifiers(tree, buffer, range.clone())
        .into_iter()
        .filter_map(|reference| {
            let import = module_bindings::react_value_import(&module, &reference)?;
            Some((reference.range, import))
        })
        .collect::<std::collections::HashMap<_, _>>();
    let reads = scope::react_reads(tree, buffer, &range, None, &[], |callee, name| {
        if callee == name {
            import_references
                .get(&name.byte_range())
                .and_then(|import| import.imported.as_deref())
                .is_some_and(|name| name.starts_with("use"))
        } else {
            callee
                .child_by_field_name("object")
                .and_then(|object| import_references.get(&object.byte_range()))
                .is_some_and(|import| matches!(import.imported.as_deref(), None | Some("default")))
                && text(buffer, name)
                    .trim_matches(['"', '\''])
                    .starts_with("use")
        }
    });
    let mut refusals = reads
        .iter()
        .filter(|read| read.kind == ReactReadKind::Hook)
        .map(|read| {
            refuse(format!(
                "The component calls the hook {}.",
                slice(buffer, read.name.clone()).trim_matches(['"', '\''])
            ))
        })
        .collect::<Vec<_>>();
    if function.has_error() {
        refusals.push(refuse("The function component declaration is incomplete."));
    }
    if function
        .children(&mut function.walk())
        .any(|node| matches!(node.kind(), "async" | "*"))
    {
        refusals.push(refuse("The component is async or a generator."));
    }
    let params = function.child_by_field_name("parameters").map_or_else(
        || {
            function
                .child_by_field_name("parameter")
                .into_iter()
                .collect()
        },
        |parameters| {
            parameters
                .named_children(&mut parameters.walk())
                .filter(|node| !node.is_extra())
                .collect::<Vec<_>>()
        },
    );
    if params.len() > 1 {
        refusals.push(refuse("The component has more than one parameter."));
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    Ok(FunctionComponent {
        declaration: statement.byte_range(),
        name: function
            .child_by_field_name("name")
            .or_else(|| {
                function
                    .parent()
                    .filter(|node| node.kind() == "variable_declarator")?
                    .child_by_field_name("name")
            })
            .map(|node| node.byte_range()),
        parameters: params
            .into_iter()
            .map(|node| class_shape::parameter(node, buffer))
            .collect(),
        body: body.byte_range(),
        expression_body: body.kind() != "statement_block",
    })
}

fn node_at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    let root = tree.0.root_node();
    (byte < root.end_byte())
        .then(|| root.named_descendant_for_byte_range(byte, byte + 1))
        .flatten()
}

fn module_statement(mut node: Node<'_>) -> Node<'_> {
    while let Some(parent) = node.parent().filter(|parent| parent.kind() != "program") {
        node = parent;
    }
    node
}

fn insertion_before(mut statement: Node<'_>, buffer: &Buffer) -> usize {
    while let Some(comment) = statement
        .prev_named_sibling()
        .filter(|node| node.kind() == "comment")
    {
        let between = slice(buffer, comment.end_byte()..statement.start_byte());
        if between.trim().is_empty() && between.bytes().filter(|byte| *byte == b'\n').count() <= 1 {
            let line_start = buffer.line_to_byte(buffer.byte_to_line(comment.start_byte()));
            if slice(buffer, line_start..comment.start_byte())
                .trim()
                .is_empty()
            {
                statement = comment;
                continue;
            }
        }
        break;
    }
    statement.start_byte()
}

fn declaration(mut node: Node<'_>) -> Node<'_> {
    if node.kind() == "export_statement" {
        node = node
            .child_by_field_name("declaration")
            .or_else(|| node.child_by_field_name("value"))
            .unwrap_or(node);
    }
    if matches!(node.kind(), "lexical_declaration" | "variable_declaration")
        && let Some(declarator) = node
            .named_child(0)
            .filter(|_| node.named_child_count() == 1)
        && let Some(value) = declarator.child_by_field_name("value")
    {
        node = value;
    }
    node
}

fn first_parameter(node: Node<'_>) -> Option<Node<'_>> {
    let param = node
        .child_by_field_name("parameter")
        .or_else(|| node.child_by_field_name("parameters")?.named_child(0))?;
    param
        .child_by_field_name("pattern")
        .or_else(|| param.child_by_field_name("name"))
        .or(Some(param))
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn text(buffer: &Buffer, node: Node<'_>) -> String {
    slice(buffer, node.byte_range())
}

fn slice(buffer: &Buffer, range: Range<usize>) -> String {
    buffer
        .slice(range)
        .map_or_else(|_| String::new(), |text| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use std::path::Path;

    fn parse(source: &str) -> (TreeSnapshot, Buffer) {
        let buffer = Buffer::new(source);
        let syntax =
            SyntaxState::new(language_for_path(Path::new("view.tsx")).unwrap(), &buffer).unwrap();
        (syntax.snapshot(), buffer)
    }

    fn range(source: &str, selected: &str) -> Range<usize> {
        let start = source.find(selected).unwrap();
        start..start + selected.len()
    }

    #[test]
    fn react_selection_requires_complete_siblings() {
        let source = "function View() { return <main><i />{'hey'}<b /></main>; }";
        let (tree, _) = parse(source);
        assert!(
            !jsx_selection(&tree, range(source, "<i />"))
                .unwrap()
                .fragment_needed
        );
        assert!(
            jsx_selection(&tree, range(source, "<i />{'hey'}"))
                .unwrap()
                .fragment_needed
        );
        assert!(jsx_selection(&tree, range(source, "'hey'}<b />")).is_err());
        assert!(jsx_selection(&tree, range(source, "<i />{'hey'}<b")).is_err());
    }

    #[test]
    fn react_captures_locals_and_parameters_but_respects_shadowing() {
        let source = "import { Label } from './label'; const n = 1;\
            export function View(props: { title: string }, items: string[]) {\
                const local = 0; return <Label>{props.title}{local + n}\
                {items.map(props => <b>{props.length}</b>)}</Label>; }";
        let (tree, buffer) = parse(source);
        let extracted = extraction(&tree, &buffer, range(source,
            "<Label>{props.title}{local + n}{items.map(props => <b>{props.length}</b>)}</Label>")).unwrap();
        assert_eq!(&source[extracted.insert_before..][..6], "export");
        assert_eq!(
            extracted
                .captures
                .iter()
                .map(|capture| (capture.name.as_str(), capture.member))
                .collect::<Vec<_>>(),
            [("title", true), ("local", false), ("items", false)]
        );
        assert_eq!(
            extracted
                .dependencies
                .iter()
                .map(|read| (read.name.as_str(), read.binding))
                .collect::<Vec<_>>(),
            [("Label", Binding::Import), ("n", Binding::Module)]
        );
    }

    #[test]
    fn react_captures_instance_members_and_preserves_key_at_the_call_site() {
        let source = "class View extends Component {\
            action = () => {}; render() {\
                return <b key={this.props.id} onClick={this.action}>{this.props.title}{this.state.count}</b>; } }";
        let (tree, buffer) = parse(source);
        let extracted = extraction(&tree, &buffer, range(source,
            "<b key={this.props.id} onClick={this.action}>{this.props.title}{this.state.count}</b>")).unwrap();
        assert_eq!(
            slice(&buffer, extracted.selection.key.unwrap()),
            "key={this.props.id}"
        );
        assert_eq!(
            extracted
                .captures
                .iter()
                .map(|capture| capture.name.as_str())
                .collect::<Vec<_>>(),
            ["action", "title", "count"]
        );
    }

    #[test]
    fn react_refuses_this_methods_unbound_this_and_hooks() {
        let source = "class View extends Component { action() {} render() {\
            return <b>{this.action()}{this}{React.useId()}</b>; } }";
        let (tree, buffer) = parse(source);
        let reasons = extraction(
            &tree,
            &buffer,
            range(source, "<b>{this.action()}{this}{React.useId()}</b>"),
        )
        .unwrap_err();
        assert!(
            reasons
                .iter()
                .any(|reason| reason.0.contains("this.action"))
        );
        assert!(
            reasons
                .iter()
                .any(|reason| reason.0.contains("this directly"))
        );
        assert!(reasons.iter().any(|reason| reason.0.contains("hook useId")));
    }

    #[test]
    fn react_extraction_refuses_calls_that_would_lose_their_receiver() {
        for (header, calls, footer) in [
            (
                "function View(props) {",
                [
                    "props.getLabel()",
                    "(props.getLabel)()",
                    "props['getLabel']()",
                    "props?.getLabel()",
                ],
                "}",
            ),
            (
                "class View extends Component { render() {",
                [
                    "this.props.getLabel()",
                    "this.state.getLabel()",
                    "this.props['getLabel']()",
                    "this['state'].getLabel()",
                ],
                "} }",
            ),
        ] {
            for call in calls {
                let jsx = format!("<span>{{{call}}}</span>");
                let source = format!("{header} return {jsx}; {footer}");
                let (tree, buffer) = parse(&source);
                let reasons = extraction(&tree, &buffer, range(&source, &jsx)).unwrap_err();
                assert!(
                    reasons.iter().any(|reason| reason.0.contains("receiver")),
                    "{source}: {reasons:?}"
                );
            }
        }
    }

    #[test]
    fn react_extraction_refuses_calls_with_typescript_wrapped_receivers() {
        for call in [
            "(props.getLabel<string>)()",
            "props.getLabel!()",
            "(props.getLabel as () => string)()",
            "(props.getLabel satisfies (() => string))()",
            "((props.getLabel<string>)!)()",
        ] {
            let jsx = format!("<span>{{{call}}}</span>");
            let source =
                format!("function View(props: {{ getLabel<T>(): string }}) {{ return {jsx}; }}");
            let (tree, buffer) = parse(&source);
            assert!(!tree.0.root_node().has_error(), "{source}");
            let result = extraction(&tree, &buffer, range(&source, &jsx));
            assert!(
                matches!(&result, Err(reasons) if reasons.iter().any(|reason| reason.0.contains("receiver"))),
                "{call}: {result:?}"
            );
        }
    }

    #[test]
    fn react_refuses_direct_writes_to_captured_props() {
        let source = "function View(props: {score: number}) { let count = 0; \
            return <b>{count++}{props.score = 1}</b>; }";
        let (tree, buffer) = parse(source);
        let reasons = extraction(
            &tree,
            &buffer,
            range(source, "<b>{count++}{props.score = 1}</b>"),
        )
        .unwrap_err();
        assert!(
            reasons
                .iter()
                .any(|reason| reason.0.contains("writes to score"))
        );
        assert!(
            reasons
                .iter()
                .any(|reason| reason.0.contains("writes to count"))
        );
    }

    #[test]
    fn react_class_walker_accepts_render_state_handlers_lifecycles_and_prop_types() {
        let source = "import * as React from 'react'; export class Counter extends React.Component<Props> {\
            static propTypes = {}; state = { count: 0 };\
            increment = () => this.setState({count: this.state.count + 1});\
            componentDidMount() { start(); } componentWillUnmount() { stop(); }\
            render() { return <b onClick={this.increment}>{this.props.label}</b>; } }";
        let (tree, buffer) = parse(source);
        let component = class_component(&tree, &buffer, source.find("render").unwrap()).unwrap();
        assert_eq!(slice(&buffer, component.state.unwrap()), "{ count: 0 }");
        assert!(slice(&buffer, component.render).contains("return <b"));
    }

    #[test]
    fn react_class_walker_checks_constructor_state() {
        let source = "import { Component } from 'react'; class View extends Component { constructor(props) { super(props);\
            this.state = { count: 0 }; } render() { return <b />; } }";
        let (tree, buffer) = parse(source);
        assert!(
            class_component(&tree, &buffer, source.find("View").unwrap())
                .unwrap()
                .state
                .is_some()
        );
        let source = source.replace("super(props);", "super(props); start();");
        let (tree, buffer) = parse(&source);
        assert!(
            class_component(&tree, &buffer, source.find("View").unwrap()).unwrap_err()[0]
                .0
                .contains("constructor")
        );
    }

    #[test]
    fn react_class_walker_refuses_unsupported_members_and_this_uses() {
        let source = "class View extends PureComponent { static defaultProps = {};\
            componentDidUpdate() {} render(x) { function later() { return this.props; }\
            this.setState(value => ({a: 1})); return <b>{this.refs}</b>; } }";
        let (tree, buffer) = parse(source);
        let reasons = class_component(&tree, &buffer, 0).unwrap_err();
        for keyword in [
            "extend Component",
            "defaultProps",
            "componentDidUpdate",
            "parameterless",
            "uses this",
        ] {
            assert!(
                reasons.iter().any(|reason| reason.0.contains(keyword)),
                "{reasons:?}"
            );
        }
    }

    #[test]
    fn react_function_walker_reads_destructured_parameters_and_refuses_hooks() {
        let source = "export const Badge = ({ label }: Props) => <b>{label}</b>;";
        let (tree, buffer) = parse(source);
        let component = function_component(&tree, &buffer, source.find("Badge").unwrap()).unwrap();
        assert_eq!(
            slice(&buffer, component.parameters[0].binding.clone()),
            "{ label }"
        );
        assert!(component.expression_body);
        let source = "function Badge() { const id = useId(); return <b>{id}</b>; }";
        let (tree, buffer) = parse(source);
        assert!(
            function_component(&tree, &buffer, 0).unwrap_err()[0]
                .0
                .contains("hook useId")
        );
    }
}
