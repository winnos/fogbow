//! Turn the accepted component shapes into same-snapshot source edits.
use std::collections::{HashMap, HashSet};

use tempest_text::Change;

use super::{
    Buffer, Node, Refusal, TreeSnapshot, class_component, declaration, refuse, slice, text,
};
use crate::class_shape::{ClassShape, MemberKind};

pub fn to_function(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
    typed: bool,
) -> Result<Vec<Change>, Vec<Refusal>> {
    let component = class_component(tree, buffer, byte)?;
    class_edits(tree, buffer, component, typed).map_err(|reason| vec![reason])
}

#[derive(Debug)]
pub struct ClassConversion {
    pub changes: Vec<Change>,
    pub bindings: Vec<std::ops::Range<usize>>,
}

pub fn to_class(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
    typed: bool,
) -> Result<ClassConversion, Vec<Refusal>> {
    let component = super::function_component(tree, buffer, byte)?;
    let root = tree.0.root_node();
    let statement = node(root, &component.declaration);
    let function = declaration(statement);
    let variable_name = function
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator")
        .and_then(|parent| parent.child_by_field_name("name"));
    let mut bindings = variable_name
        .into_iter()
        .chain(function.child_by_field_name("name"))
        .map(|name| name.byte_range())
        .collect::<Vec<_>>();
    if bindings.is_empty()
        && statement.kind() == "export_statement"
        && let Some(keyword) = statement
            .children(&mut statement.walk())
            .find(|node| node.kind() == "default")
    {
        bindings.push(keyword.byte_range());
    }
    let changes = function_edits(tree, buffer, component, typed).map_err(|reason| vec![reason])?;
    Ok(ClassConversion { changes, bindings })
}

fn function_edits(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    component: super::FunctionComponent,
    typed: bool,
) -> Result<Vec<Change>, Refusal> {
    let root = tree.0.root_node();
    let statement = node(root, &component.declaration);
    let function = declaration(statement);
    let (mut prefix, suffix) = declaration_affixes(statement, function, buffer)?;
    let variable = function
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator");
    let name = if let Some(variable) = variable {
        if !variable
            .child_by_field_name("name")
            .is_some_and(|name| name.kind() == "identifier")
        {
            return Err(refuse("The component requires a simple variable name."));
        }
        if let Some(annotation) = variable.child_by_field_name("type") {
            prefix = slice(buffer, statement.start_byte()..annotation.start_byte())
                + &slice(buffer, annotation.end_byte()..function.start_byte());
        }
        function
            .child_by_field_name("name")
            .map(|name| name.byte_range())
    } else {
        component.name
    };
    let body = node(root, &component.body);
    for inner in descendants(function) {
        if !(inner.kind() == "this"
            || (inner.kind() == "meta_property" && has_token(inner, "new"))
            || (inner.kind() == "identifier" && text(buffer, inner) == "arguments"))
        {
            continue;
        }
        if std::iter::successors(inner.parent(), Node::parent).find(|ancestor| {
            crate::scope::function(*ancestor)
                && (ancestor.kind() != "arrow_function" || *ancestor == function)
        }) == Some(function)
        {
            return Err(refuse(
                "The function uses this, arguments or new.target from its component scope.",
            ));
        }
    }
    let mut taken = identifiers(root, buffer);
    let (imports, mut edits) = react_imports(root, buffer, &["Component"], &mut taken, None);
    let parent = &imports["Component"];
    let generics = function
        .child_by_field_name("type_parameters")
        .map_or_else(String::new, |generics| text(buffer, generics));
    let mut render = Vec::new();
    let mut base = parent.clone();
    let mut jsdoc = String::new();
    if let Some(parameter) = component.parameters.first() {
        let binding = node(root, &parameter.binding);
        if parameter.rest
            || !matches!(
                binding.kind(),
                "identifier" | "object_pattern" | "array_pattern"
            )
        {
            return Err(refuse("The component requires a single props binding."));
        }
        let reassigned = crate::scope::free_identifiers(tree, buffer, component.body.clone())
            .iter()
            .any(|read| {
                read.declaration.as_ref().is_some_and(|declaration| {
                    super::contains(&parameter.binding, declaration)
                        && super::writes_value(node(root, &read.range))
                })
            });
        if reassigned && binding.kind() != "identifier" {
            return Err(refuse(
                "The component reassigns a destructured props binding.",
            ));
        }
        let keyword = if reassigned { "let" } else { "const" };
        let binding = text(buffer, binding);
        let props = if let Some(initial) = &parameter.initializer {
            format!(
                "this.props === undefined ? {} : this.props",
                slice(buffer, initial.clone())
            )
        } else {
            "this.props".into()
        };
        render.push(format!("{keyword} {binding} = {props};"));
        if typed {
            let mut ty = parameter.annotation.as_ref().map_or_else(
                || {
                    variable
                        .and_then(|variable| variable.child_by_field_name("type")?.named_child(0))
                        .map_or_else(
                            || "any".into(),
                            |ty| format!("Parameters<{}>[0]", text(buffer, ty)),
                        )
                },
                |range| slice(buffer, range.clone()),
            );
            if parameter.optional || parameter.initializer.is_some() {
                ty = format!("({ty}) | undefined");
            }
            base.push_str(&format!("<{ty}>"));
        } else {
            let tag = crate::declaration::preceding_jsdoc(statement, buffer).and_then(|comment| {
                crate::call_sites::read_jsdoc(comment, buffer)
                    .params
                    .into_iter()
                    .next()
            });
            let ty = tag
                .as_ref()
                .and_then(|tag| tag.ty.clone())
                .map_or_else(|| "any".into(), |range| slice(buffer, range));
            let extends = format!("@extends {{{parent}<{ty}>}}");
            if let Some(tag) = tag {
                edits.push(Change::new(tag.tag_start..tag.name.end, extends));
            } else {
                jsdoc = format!("/** {extends} */\n");
            }
        }
    }
    render.push(if component.expression_body {
        format!("return {};", text(buffer, body))
    } else if component.parameters.is_empty() {
        // The original block becomes render's body when there are no new bindings.
        slice(buffer, body.start_byte() + 1..body.end_byte() - 1)
    } else {
        // Isolate the original body from the generated props binding.
        text(buffer, body)
    });
    let returns = function
        .child_by_field_name("return_type")
        .map_or_else(String::new, |ty| annotation(buffer, Some(&ty.byte_range())));
    let name = name.map_or(String::new(), |range| format!(" {}", slice(buffer, range)));
    let render = render
        .iter()
        .map(|statement| format!("    {statement}"))
        .collect::<Vec<_>>()
        .join("\n");
    let replacement = format!(
        "{jsdoc}{prefix}class{name}{generics} extends {base} {{\n  render(){returns} {{\n{render}\n  }}\n}}{suffix}"
    );
    edits.push(Change::new(component.declaration, replacement));
    Ok(edits)
}

fn class_edits(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    component: super::ClassComponent,
    typed: bool,
) -> Result<Vec<Change>, Refusal> {
    let root = tree.0.root_node();
    let shape = &component.shape;
    let statement = node(root, &component.declaration);
    let class = declaration(statement);
    let name = shape.name.as_ref().map(|name| name.text.as_str());
    let (prefix, suffix) = declaration_affixes(statement, class, buffer)?;
    let binding = class
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator")
        .and_then(|declarator| declarator.child_by_field_name("name"))
        .filter(|node| node.kind() == "identifier")
        .map(|node| text(buffer, node));
    if name.is_none() && binding.is_none() && prefix != "export default " {
        return Err(refuse("The class needs a component name."));
    }
    let mut taken = identifiers(root, buffer);
    let props = fresh("componentProps", &mut taken);
    let mut state = HashMap::new();
    let fields = component
        .state
        .as_ref()
        .map(|range| object_fields(node(root, range), buffer))
        .transpose()?
        .unwrap_or_default();
    for (key, _) in &fields {
        let local = fresh(key, &mut taken);
        let setter = fresh(&setter_name(key), &mut taken);
        state.insert(key.clone(), (local, setter));
    }
    let mut handlers = HashMap::new();
    for member in &shape.members {
        if member.kind == MemberKind::Field
            && !member.modifiers.is_static
            && let Some(name) = member.name.as_ref().filter(|name| name.text != "state")
        {
            handlers.insert(name.text.clone(), fresh(&name.text, &mut taken));
        }
    }

    let lifecycles = ["componentDidMount", "componentWillUnmount"].map(|name| {
        shape.members.iter().find(|member| {
            member
                .name
                .as_ref()
                .is_some_and(|member| member.text == name)
        })
    });
    let [mount, unmount] = lifecycles.map(|member| {
        member
            .and_then(|member| member.body.as_ref())
            .map(|range| node(root, range))
    });
    check_effect_captures(root, buffer, shape, &handlers, mount, unmount)?;
    let mut requested = Vec::new();
    if !fields.is_empty() {
        requested.push("useState");
    }
    if lifecycles.iter().any(Option::is_some) {
        requested.push("useEffect");
    }
    let (imports, mut edits) = react_imports(
        root,
        buffer,
        &requested,
        &mut taken,
        unused_component_import(root, buffer, &shape.extends[0].expression),
    );
    let mut rewrite = ClassRewrite {
        buffer,
        state: &state,
        handlers: &handlers,
        props: &props,
        reads_props: false,
        initializing_state: true,
    };
    let mut lines = Vec::new();
    for (key, value) in fields {
        let (local, setter) = &state[&key];
        let initial = rewrite.source(value)?;
        // A constructor parameter can be referenced directly by its initializer.
        let initial = if let Some(constructor) = shape.constructor()
            && crate::scope::free_identifiers(tree, buffer, value.byte_range())
                .iter()
                .any(|read| read.declaration.as_ref() == Some(&constructor.parameters[0].binding))
        {
            rewrite.reads_props = true;
            format!("((props) => ({initial}))({props})")
        } else {
            initial
        };
        let annotation = if typed {
            shape.extends[0].type_arguments.get(1).map_or_else(
                || member_state_annotation(root, buffer, shape, &key),
                |range| format!("<({})[{key:?}]>", slice(buffer, range.clone())),
            )
        } else {
            String::new()
        };
        lines.push(format!(
            "const [{local}, {setter}] = {}{annotation}(() => ({initial}));",
            imports["useState"]
        ));
    }
    rewrite.initializing_state = false;
    for member in &shape.members {
        if let Some(local) = member
            .name
            .as_ref()
            .and_then(|name| handlers.get(&name.text))
        {
            let initial = rewrite.source(node(root, member.initializer.as_ref().unwrap()))?;
            let annotation = annotation(buffer, member.annotation.as_ref());
            lines.push(format!("const {local}{annotation} = {initial};"));
        }
    }
    if lifecycles.iter().any(Option::is_some) {
        let mut effect = Vec::new();
        if let Some(mount) = lifecycles[0] {
            // Keep the method's local scope and the meaning of an early return.
            let body = rewrite.source(node(root, mount.body.as_ref().unwrap()))?;
            effect.push(format!("(() => {body})();"));
        }
        if let Some(unmount) = lifecycles[1] {
            let body = rewrite.source(node(root, unmount.body.as_ref().unwrap()))?;
            effect.push(format!("return () => {body};"));
        }
        lines.push(format!(
            "{}(() => {{\n{}\n}}, []);",
            imports["useEffect"],
            indent_statements(&effect)
        ));
    }
    let render = rewrite.source(node(root, &component.render))?;
    // Render's block stays nested so it cannot shadow hook initializers or handlers.
    lines.push(render);
    let props_type = shape.extends[0].type_arguments.first();
    let parameters = match (typed, rewrite.reads_props, props_type) {
        (true, true, None) => format!("{props}: {{}}"),
        (true, used, Some(ty)) => {
            let name = if used { props } else { format!("_{props}") };
            format!("{name}: {}", slice(buffer, ty.clone()))
        }
        (false, true, _) => props,
        _ => String::new(),
    };
    let generics = class
        .child_by_field_name("type_parameters")
        .map_or_else(String::new, |generics| text(buffer, generics));
    let render_annotation = shape
        .members
        .iter()
        .find(|member| member.body.as_ref() == Some(&component.render))
        .map_or_else(String::new, |member| {
            annotation(buffer, member.annotation.as_ref())
        });
    let name = name.map_or(String::new(), |name| format!(" {name}"));
    let mut replacement = format!(
        "{prefix}function{name}{generics}({parameters}){render_annotation} {{\n{}\n}}{suffix}",
        indent_statements(&lines)
    );
    if let Some(member) = shape
        .members
        .iter()
        .find(|member| member.modifiers.is_static)
    {
        let name = binding
            .as_deref()
            .or_else(|| shape.name.as_ref().map(|name| name.text.as_str()))
            .ok_or_else(|| refuse("Static propTypes requires a named component."))?;
        let initializer = node(root, member.initializer.as_ref().unwrap());
        if descendants(initializer).any(|node| node.kind() == "this") {
            return Err(refuse("Static propTypes cannot refer to this."));
        }
        replacement.push_str(&format!(
            "\n{name}.propTypes = {};",
            text(buffer, initializer)
        ));
    }
    edits.push(Change::new(component.declaration, replacement));
    Ok(edits)
}

fn check_effect_captures(
    root: Node<'_>,
    buffer: &Buffer,
    shape: &ClassShape,
    handlers: &HashMap<String, String>,
    mount: Option<Node<'_>>,
    unmount: Option<Node<'_>>,
) -> Result<(), Refusal> {
    let captured = |name: &str| matches!(name, "props" | "state");
    let reason = |name| {
        refuse(format!(
            "{name} reads props or state that the effect would capture at mount-time."
        ))
    };
    let mut pending = mount
        .into_iter()
        .map(|body| ("componentDidMount", body))
        .chain(unmount.map(|body| ("componentWillUnmount", body)))
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    while let Some((name, body)) = pending.pop() {
        for (expression, member) in descendants(body)
            .filter_map(|expression| this_member(expression, buffer).map(|name| (expression, name)))
        {
            if captured(&member)
                && (name != "componentDidMount"
                    || std::iter::successors(expression.parent(), Node::parent)
                        .take_while(|ancestor| *ancestor != body)
                        .any(crate::scope::function))
            {
                return Err(reason(name));
            }
            if let Some((handler, _)) = handlers.get_key_value(&member)
                && seen.insert(handler.as_str())
                && let Some(initializer) = shape
                    .members
                    .iter()
                    .find(|item| item.name.as_ref().is_some_and(|name| name.text == *handler))
                    .and_then(|item| item.initializer.as_ref())
            {
                pending.push((handler.as_str(), node(root, initializer)));
            }
        }
    }
    Ok(())
}

fn member_state_annotation(
    root: Node<'_>,
    buffer: &Buffer,
    shape: &ClassShape,
    key: &str,
) -> String {
    shape
        .members
        .iter()
        .find(|member| {
            member
                .name
                .as_ref()
                .is_some_and(|name| name.text == "state")
        })
        .and_then(|member| member.annotation.as_ref())
        .map_or_else(String::new, |range| {
            let ty = text(buffer, node(root, range));
            format!("<({})[{key:?}]>", ty.trim_start_matches(':').trim())
        })
}

fn annotation(buffer: &Buffer, range: Option<&std::ops::Range<usize>>) -> String {
    range.map_or_else(String::new, |range| {
        let ty = slice(buffer, range.clone());
        format!(": {}", ty.trim_start_matches(':').trim())
    })
}

struct ClassRewrite<'a> {
    buffer: &'a Buffer,
    state: &'a HashMap<String, (String, String)>,
    handlers: &'a HashMap<String, String>,
    props: &'a str,
    reads_props: bool,
    initializing_state: bool,
}

impl ClassRewrite<'_> {
    fn source(&mut self, outer: Node<'_>) -> Result<String, Refusal> {
        let mut edits = Vec::new();
        self.collect(outer, &mut edits)?;
        let mut source = text(self.buffer, outer);
        for edit in edits.into_iter().rev() {
            source.replace_range(
                edit.range.start - outer.start_byte()..edit.range.end - outer.start_byte(),
                edit.text(),
            );
        }
        Ok(source)
    }

    fn collect(&mut self, node: Node<'_>, edits: &mut Vec<Change>) -> Result<(), Refusal> {
        if self.initializing_state
            && this_member(node, self.buffer).is_some_and(|name| name != "props")
        {
            return Err(refuse(
                "State initializers can only read props from the instance.",
            ));
        }
        if node.kind() == "this" || node.kind() == "this_type" {
            return Err(refuse(
                "The class uses this in a way that cannot be converted.",
            ));
        }
        if node.kind() == "identifier" && text(self.buffer, node) == "arguments" {
            return Err(refuse("The class uses a method's arguments object."));
        }
        if node.kind() == "call_expression"
            && node
                .child_by_field_name("function")
                .and_then(|callee| this_member(callee, self.buffer))
                .as_deref()
                == Some("setState")
        {
            if node.child_by_field_name("optional_chain").is_some() {
                return Err(refuse("Optional setState calls cannot be converted."));
            }
            let object = node
                .child_by_field_name("arguments")
                .and_then(|args| {
                    args.named_children(&mut args.walk())
                        .find(|node| !node.is_extra())
                })
                .ok_or_else(|| refuse("The class uses an unsupported setState call."))?;
            let mut setters = Vec::new();
            let mut values = Vec::new();
            for (key, value) in object_fields(object, self.buffer)? {
                let (_, setter) = self.state.get(&key).ok_or_else(|| unknown_state(&key))?;
                setters.push(setter.as_str());
                values.push(self.source(value)?);
            }
            let replacement = if let ([setter], [value]) = (setters.as_slice(), values.as_slice()) {
                format!("{setter}({value})")
            } else {
                // Compute every value before invoking any setter, as in the object update.
                let parameters = (0..setters.len())
                    .map(|i| format!("next{i}"))
                    .collect::<Vec<_>>();
                let calls = setters
                    .iter()
                    .zip(&parameters)
                    .map(|(setter, parameter)| format!("{setter}({parameter});"))
                    .collect::<Vec<_>>();
                format!(
                    "(({}) => {{ {} }})({})",
                    parameters.join(", "),
                    calls.join(" "),
                    values.join(", ")
                )
            };
            edits.push(Change::new(node.byte_range(), replacement));
            return Ok(());
        }
        if matches!(node.kind(), "member_expression" | "subscript_expression")
            && let Some(object) = node.child_by_field_name("object")
            && this_member(object, self.buffer).as_deref() == Some("state")
        {
            let key = node
                .child_by_field_name("property")
                .or_else(|| {
                    node.child_by_field_name("index")
                        .filter(|index| matches!(index.kind(), "string" | "number"))
                })
                .ok_or_else(|| refuse("Read state through a named state property."))?;
            let key = text(self.buffer, key);
            let key = key.trim_matches(['"', '\'']);
            let (local, _) = self.state.get(key).ok_or_else(|| unknown_state(key))?;
            replace_read(node, local, edits)?;
            return Ok(());
        }
        if let Some(name) = this_member(node, self.buffer) {
            let local = match name.as_str() {
                "props" => {
                    self.reads_props = true;
                    self.props
                }
                "state" => return Err(refuse("Read state through a named state property.")),
                _ => self.handlers.get(&name).ok_or_else(|| {
                    refuse(format!("The instance member {name} cannot be converted."))
                })?,
            };
            // Props is allowed as an object, but assigning to a prop must remain forbidden.
            if name == "props"
                && let Some(parent) = node.parent().filter(|parent| {
                    matches!(parent.kind(), "member_expression" | "subscript_expression")
                })
                && parent.child_by_field_name("object") == Some(node)
                && super::writes_value(parent)
            {
                return Err(refuse("The class writes directly to props."));
            }
            replace_read(node, local, edits)?;
            return Ok(());
        }
        for child in node
            .named_children(&mut node.walk())
            .filter(|child| !child.is_extra())
        {
            self.collect(child, edits)?;
        }
        Ok(())
    }
}

fn this_member(node: Node<'_>, buffer: &Buffer) -> Option<String> {
    (node.kind() == "member_expression"
        && node.child_by_field_name("optional_chain").is_none()
        && node.child_by_field_name("object")?.kind() == "this")
        .then(|| text(buffer, node.child_by_field_name("property").unwrap()))
}

fn replace_read(node: Node<'_>, local: &str, edits: &mut Vec<Change>) -> Result<(), Refusal> {
    if super::writes_value(node)
        || node.parent().is_some_and(|parent| {
            parent.kind() == "unary_expression"
                && parent.child(0).is_some_and(|op| op.kind() == "delete")
        })
    {
        return Err(refuse(
            "The class directly changes a prop, state property or handler.",
        ));
    }
    if node.parent().is_some_and(|parent| {
        matches!(
            parent.kind(),
            "jsx_opening_element" | "jsx_self_closing_element" | "jsx_closing_element"
        )
    }) && local
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
    {
        return Err(refuse(
            "An instance member used as a JSX tag needs an uppercase name.",
        ));
    }
    edits.push(Change::new(node.byte_range(), local));
    Ok(())
}

fn unknown_state(key: &str) -> Refusal {
    refuse(format!(
        "The state property {key} has no object-literal initializer."
    ))
}

fn object_fields<'tree>(
    object: Node<'tree>,
    buffer: &Buffer,
) -> Result<Vec<(String, Node<'tree>)>, Refusal> {
    let mut fields = Vec::new();
    let mut keys = HashSet::new();
    for pair in object
        .named_children(&mut object.walk())
        .filter(|node| !node.is_extra())
    {
        let (key, value) = if pair.kind() == "shorthand_property_identifier" {
            (pair, pair)
        } else {
            let (Some(key), Some(value)) = (
                pair.child_by_field_name("key"),
                pair.child_by_field_name("value"),
            ) else {
                return Err(refuse("State requires explicit object-literal properties."));
            };
            (key, value)
        };
        let spelling = text(buffer, key);
        let key = spelling.trim_matches(['"', '\'']);
        if spelling.contains('\\') || !keys.insert(key.to_owned()) || key == "__proto__" {
            return Err(refuse(format!("State property {key} cannot be converted.")));
        }
        fields.push((key.to_owned(), value));
    }
    Ok(fields)
}

fn setter_name(key: &str) -> String {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => format!("set{}{}", first.to_uppercase(), chars.as_str()),
        None => "setValue".into(),
    }
}

pub(super) fn node<'tree>(root: Node<'tree>, range: &std::ops::Range<usize>) -> Node<'tree> {
    root.named_descendant_for_byte_range(range.start, range.end)
        .expect("validated syntax range")
}

fn declaration_affixes(
    statement: Node<'_>,
    inner: Node<'_>,
    buffer: &Buffer,
) -> Result<(String, &'static str), Refusal> {
    if inner
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declarator")
    {
        let prefix = slice(buffer, statement.start_byte()..inner.start_byte());
        return Ok((prefix, ";"));
    }
    if statement.kind() == "export_statement" {
        if statement
            .children(&mut statement.walk())
            .any(|token| token.kind() == "default")
        {
            return Ok(("export default ".into(), ""));
        }
        return Ok(("export ".into(), ""));
    }
    if statement == inner {
        Ok((String::new(), ""))
    } else {
        Err(refuse("Select a standalone component declaration."))
    }
}

fn identifiers(root: Node<'_>, buffer: &Buffer) -> HashSet<String> {
    descendants(root)
        .filter(|node| {
            matches!(
                node.kind(),
                "identifier"
                    | "type_identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            )
        })
        .map(|node| text(buffer, node))
        .collect()
}

pub(super) fn descendants(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut pending = vec![root];
    std::iter::from_fn(move || {
        let node = pending.pop()?;
        pending.extend(
            node.named_children(&mut node.walk())
                .filter(|node| !node.is_extra() || node.kind() == "comment"),
        );
        Some(node)
    })
}

fn fresh(base: &str, taken: &mut HashSet<String>) -> String {
    const RESERVED: &str = "abstract arguments as await boolean break case catch class const
        constructor continue debugger default delete do else enum eval export extends false finally
        for from function get if implements import in instanceof interface let new null of package
        private protected public return set static super switch this throw true try type typeof
        var void while with yield";
    let identifier_start = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '$';
    let base = if base.chars().next().is_some_and(identifier_start)
        && base
            .chars()
            .all(|c| identifier_start(c) || c.is_ascii_digit())
        && !RESERVED.split_ascii_whitespace().any(|word| word == base)
    {
        base
    } else {
        "stateValue"
    };
    if taken.insert(base.into()) {
        return base.into();
    }
    (2..)
        .map(|index| format!("{base}{index}"))
        .find(|name| taken.insert(name.clone()))
        .unwrap()
}

fn react_imports<'a>(
    root: Node<'_>,
    buffer: &Buffer,
    requested: &[&'a str],
    taken: &mut HashSet<String>,
    obsolete: Option<Node<'_>>,
) -> (HashMap<&'a str, String>, Vec<Change>) {
    let mut bindings = HashMap::new();
    let mut named_list = None;
    let mut existing = None;
    let mut last_import = None;
    for statement in root
        .named_children(&mut root.walk())
        .filter(|node| node.kind() == "import_statement")
    {
        last_import = Some(statement);
        if !statement
            .child_by_field_name("source")
            .is_some_and(|source| matches!(text(buffer, source).as_str(), "\"react\"" | "'react'"))
            || has_token(statement, "type")
        {
            continue;
        }
        existing = Some(statement);
        let Some(clause) = statement
            .named_children(&mut statement.walk())
            .find(|node| node.kind() == "import_clause")
        else {
            continue;
        };
        for binding in clause.named_children(&mut clause.walk()) {
            match binding.kind() {
                "named_imports" => {
                    named_list = Some(binding);
                    for specifier in binding
                        .named_children(&mut binding.walk())
                        .filter(|node| !has_token(*node, "type"))
                    {
                        if let Some(name) = specifier.child_by_field_name("name")
                            && let Some(&key) =
                                requested.iter().find(|key| **key == text(buffer, name))
                        {
                            let local = specifier.child_by_field_name("alias").unwrap_or(name);
                            bindings.insert(key, text(buffer, local));
                        }
                    }
                }
                "namespace_import" | "identifier" => {
                    let local = binding.named_child(0).unwrap_or(binding);
                    for &key in requested {
                        bindings
                            .entry(key)
                            .or_insert_with(|| format!("{}.{key}", text(buffer, local)));
                    }
                }
                _ => {}
            }
        }
    }
    let mut missing = Vec::new();
    for &key in requested {
        bindings.entry(key).or_insert_with(|| {
            let local = fresh(key, taken);
            missing.push(if local == key {
                local.clone()
            } else {
                format!("{key} as {local}")
            });
            local
        });
    }
    let mut edits = Vec::new();
    if let Some(specifier) = obsolete {
        if !missing.is_empty() && specifier.parent() == named_list {
            edits.push(Change::new(specifier.byte_range(), missing.join(", ")));
            return (bindings, edits);
        }
        edits.push(remove_import_binding(specifier, buffer));
    }
    if !missing.is_empty() {
        let specifiers = missing.join(", ");
        if let Some(list) = named_list {
            let at = list.start_byte() + 1;
            let comma = if list
                .named_children(&mut list.walk())
                .any(|node| node.kind() == "import_specifier")
            {
                ", "
            } else {
                " "
            };
            let trailing = if slice(buffer, at..list.end_byte()).starts_with(char::is_whitespace) {
                ""
            } else {
                " "
            };
            edits.push(Change::new(
                at..at,
                format!(" {specifiers}{}{trailing}", comma.trim_end()),
            ));
        } else {
            let (at, prefix) = existing.or(last_import).map_or_else(
                || {
                    // Keep a file-level directive or license ahead of a new import.
                    let end = root
                        .named_children(&mut root.walk())
                        .filter(|node| !node.is_extra())
                        .take_while(|node| {
                            node.kind() == "hash_bang_line"
                                || (node.kind() == "expression_statement"
                                    && node
                                        .named_child(0)
                                        .is_some_and(|node| node.kind() == "string"))
                        })
                        .last()
                        .map(|node| node.end_byte());
                    end.map_or((0, ""), |at| (at, "\n"))
                },
                |statement| (statement.end_byte(), "\n"),
            );
            edits.push(Change::new(
                at..at,
                format!("{prefix}import {{ {specifiers} }} from \"react\";\n"),
            ));
        }
    }
    (bindings, edits)
}

fn unused_component_import<'tree>(
    root: Node<'tree>,
    buffer: &Buffer,
    base: &std::ops::Range<usize>,
) -> Option<Node<'tree>> {
    if slice(buffer, base.clone()) != "Component" {
        return None;
    }
    let specifier = descendants(root).find(|node| {
        node.kind() == "import_specifier"
            && !has_token(*node, "type")
            && node
                .child_by_field_name("name")
                .is_some_and(|name| text(buffer, name) == "Component")
            && node
                .child_by_field_name("alias")
                .is_none_or(|alias| text(buffer, alias) == "Component")
            && node
                .parent()
                .and_then(|list| list.parent())
                .and_then(|clause| clause.parent())
                .is_some_and(|statement| {
                    !has_token(statement, "type")
                        && statement
                            .child_by_field_name("source")
                            .is_some_and(|source| {
                                matches!(text(buffer, source).as_str(), "\"react\"" | "'react'")
                            })
                })
    })?;
    let used = descendants(root).any(|node| {
        matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
                | "jsx_identifier"
        ) && node.byte_range() != *base
            && node.parent() != Some(specifier)
            && text(buffer, node) == "Component"
    });
    (!used).then_some(specifier)
}

fn remove_import_binding(specifier: Node<'_>, buffer: &Buffer) -> Change {
    let list = specifier.parent().unwrap();
    if list
        .named_children(&mut list.walk())
        .filter(|node| node.kind() == "import_specifier")
        .count()
        > 1
    {
        let next_comma = specifier.next_sibling().filter(|token| token.kind() == ",");
        let previous_comma = std::iter::successors(specifier.prev_sibling(), Node::prev_sibling)
            .find(|token| token.kind() == ",");
        let range = if let Some(comma) = next_comma {
            specifier.start_byte()..comma.end_byte()
        } else if let Some(comma) = previous_comma {
            comma.start_byte()..specifier.end_byte()
        } else {
            specifier.byte_range()
        };
        return Change::new(range, "");
    }
    if let Some(comma) = std::iter::successors(list.prev_sibling(), Node::prev_sibling)
        .find(|token| token.kind() == ",")
    {
        return Change::new(comma.start_byte()..list.end_byte(), "");
    }
    let statement = list.parent().unwrap().parent().unwrap();
    let source = statement.child_by_field_name("source").unwrap();
    Change::new(
        statement.byte_range(),
        format!(
            "import {}",
            slice(buffer, source.start_byte()..statement.end_byte())
        ),
    )
}

fn has_token(node: Node<'_>, kind: &str) -> bool {
    node.children(&mut node.walk())
        .any(|token| token.kind() == kind)
}

fn indent_statements(lines: &[String]) -> String {
    // Keep the interior of copied statements byte-for-byte, including template literals.
    lines
        .iter()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use std::path::Path;

    fn convert(source: &str) -> Result<String, Vec<Refusal>> {
        let buffer = Buffer::new(source);
        let language = language_for_path(Path::new("view.tsx")).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        let mut edits = to_function(&tree, &buffer, source.find("View").unwrap(), true)?;
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        let mut output = source.to_owned();
        for edit in edits.into_iter().rev() {
            output.replace_range(edit.range.clone(), edit.text());
        }
        assert!(
            !SyntaxState::new(language, &Buffer::new(&output))
                .unwrap()
                .snapshot()
                .0
                .root_node()
                .has_error(),
            "{output}"
        );
        Ok(output)
    }

    #[test]
    fn react_class_conversion_rewrites_constructor_state_handlers_effect_and_prop_types() {
        let output = convert(
            r#"import * as React from "react";
export class View extends React.Component<{ step: number }, { count: number; active: boolean }> {
  constructor(props: { step: number }) {
    super(props);
    this.state = { count: props.step, active: true };
  }
  static propTypes = { step: Number };
  increment = () => this.setState({ count: this.state.count + this.props.step, active: false });
  listener = () => report("ready");
  componentDidMount() { register(this.listener); }
  componentWillUnmount() { unregister(this.listener); }
  render() { return <b onClick={this.increment}>{this.state.count}</b>; }
}"#,
        )
        .unwrap();
        for piece in [
            "export function View(componentProps: { step: number })",
            "const [count, setCount] = React.useState",
            "const [active, setActive] = React.useState",
            "((props) => (props.step))(componentProps)",
            "setCount(next0); setActive(next1);",
            ")(count + componentProps.step, false)",
            "React.useEffect(() => {",
            "register(listener);",
            "return () => { unregister(listener); };",
            "}, []);",
            "<b onClick={increment}>{count}</b>",
            "View.propTypes = { step: Number };",
        ] {
            assert!(output.contains(piece), "{piece}\n{output}");
        }
        assert!(!output.contains("this."), "{output}");
    }

    #[test]
    fn react_class_conversion_refuses_a_non_react_base() {
        for source in [
            "class Component { constructor() { register(this); } } \
             class View extends Component { render() { return <b />; } }",
            "import { Component } from './framework'; \
             class View extends Component { render() { return <b />; } }",
            "const React = { Component: CustomBase }; \
             class View extends React.Component { render() { return <b />; } }",
            "import { Other as Component } from 'react'; \
             class View extends Component { render() { return <b />; } }",
            "import type { Component } from 'react'; \
             class View extends Component { render() { return <b />; } }",
        ] {
            let reasons = convert(source).unwrap_err();
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.0.contains("import from react")),
                "{source}: {reasons:?}"
            );
        }
    }

    #[test]
    fn react_class_conversion_reuses_or_cleans_up_the_base_import() {
        let source = "import { Component } from \"react\"; class View extends Component { render() { return <b />; } }";
        let output = convert(source).unwrap();
        assert!(output.starts_with("import \"react\";"), "{output}");
        let source = format!("{source} class Other extends Component {{}}");
        let output = convert(&source).unwrap();
        assert!(
            output.starts_with("import { Component } from \"react\";"),
            "{output}"
        );
    }

    #[test]
    fn react_function_conversion_handles_typed_arrows_and_reuses_react_bindings() {
        for (import, base) in [
            ("import { Component as Parent } from \"react\";\n", "Parent"),
            ("import * as React from \"react\";\n", "React.Component"),
            ("import { createElement } from \"react\";\n", "Component"),
            ("", "Component"),
        ] {
            let source =
                format!("{import}export const View = ({{ label }}: Props) => <b>{{label}}</b>;");
            let buffer = Buffer::new(&source);
            let lang = language_for_path("view.tsx").unwrap();
            let tree = SyntaxState::new(lang, &buffer).unwrap().snapshot();
            let mut changes = to_class(&tree, &buffer, source.find("View").unwrap(), true)
                .unwrap()
                .changes;
            changes.sort_by_key(|edit| (edit.range.start, edit.range.end));
            let mut output = source;
            for edit in changes.into_iter().rev() {
                output.replace_range(edit.range.clone(), edit.text());
            }
            assert!(
                output.contains(&format!("const View = class extends {base}<Props>")),
                "{output}"
            );
            assert!(output.contains("const { label } = this.props;"), "{output}");
            assert!(output.contains("return <b>{label}</b>;"), "{output}");
            assert_eq!(output.matches("from \"react\"").count(), 1, "{output}");
            assert!(
                !SyntaxState::new(lang, &Buffer::new(&output))
                    .unwrap()
                    .tree()
                    .root_node()
                    .has_error(),
                "{output}"
            );
        }
    }

    #[test]
    fn react_function_conversion_refuses_imported_hooks_called_through_aliases() {
        for (import, call, name) in [
            (
                "import { useState as state } from 'react';",
                "state(0)",
                "state",
            ),
            ("import * as UI from 'react';", "UI.useId()", "useId"),
            ("import * as UI from 'react';", "UI.use(0)", "use"),
            (
                "import * as UI from 'react';",
                "UI['useState'](0)",
                "useState",
            ),
        ] {
            let source =
                format!("{import} function View() {{ const [n] = {call}; return <b>{{n}}</b>; }}");
            let buffer = Buffer::new(&source);
            let lang = language_for_path("view.tsx").unwrap();
            let tree = SyntaxState::new(lang, &buffer).unwrap().snapshot();
            let reasons = to_class(&tree, &buffer, source.find("View").unwrap(), true).unwrap_err();
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.0.contains(&format!("calls the hook {name}"))),
                "{source}: {reasons:?}"
            );
        }
    }

    #[test]
    fn react_function_conversion_refuses_a_quoted_hook_import() {
        let source = "import { 'useState' as state } from 'react'; \
                      function View() { const [n] = state(0); return <b>{n}</b>; }";
        let buffer = Buffer::new(source);
        let lang = language_for_path("view.tsx").unwrap();
        let tree = SyntaxState::new(lang, &buffer).unwrap().snapshot();
        let reasons = to_class(&tree, &buffer, source.find("View").unwrap(), true).unwrap_err();
        assert!(
            reasons
                .iter()
                .any(|reason| reason.0.contains("calls the hook state"))
        );
    }

    #[test]
    fn react_class_conversion_accepts_a_quoted_component_import() {
        let source = "import { 'Component' as Component } from 'react'; \
                      class View extends Component { render() { return <b />; } }";
        let output = convert(source).unwrap();
        assert!(output.contains("function View"), "{output}");
    }

    #[test]
    fn react_function_conversion_refuses_hooks_in_parameters_and_nested_calls() {
        for source in [
            "function View({ value } = useProps()) { return <b>{value}</b>; }",
            "const View = () => <b>{(useId)()}</b>;",
            "const View = () => <b>{React[\"useId\"]()}</b>;",
            "const View = () => <b>{items.map(() => React.useId())}</b>;",
        ] {
            let buffer = Buffer::new(source);
            let lang = language_for_path("view.tsx").unwrap();
            let tree = SyntaxState::new(lang, &buffer).unwrap().snapshot();
            let reasons = to_class(&tree, &buffer, source.find("View").unwrap(), true).unwrap_err();
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.0.contains("calls the hook")),
                "{source}: {reasons:?}"
            );
        }
    }

    #[test]
    fn react_class_conversion_refuses_lifecycles_that_would_capture_initial_values() {
        for (members, name) in [
            (
                "componentWillUnmount() { report(this.props.id); }",
                "componentWillUnmount",
            ),
            (
                "state = { count: 0 }; handler = () => report(this.state.count); \
                 componentDidMount() { register(this.handler); }",
                "handler",
            ),
            (
                "handler = () => report(this.props.id); wrapper = () => this.handler(); \
                 componentDidMount() { register(this.wrapper); }",
                "handler",
            ),
        ] {
            let source = format!(
                "import {{ Component }} from 'react'; class View extends Component {{ \
                 {members} render() {{ return <b />; }} }}"
            );
            let reasons = convert(&source).unwrap_err();
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.0.contains(name) && reason.0.contains("mount-time")),
                "{source}: {reasons:?}"
            );
        }
    }

    #[test]
    fn react_class_conversion_refuses_mount_closures_reading_state() {
        let source = "import { Component } from 'react'; class View extends Component { \
                      state = { n: 0 }; componentDidMount() { \
                      setInterval(() => this.setState({ n: this.state.n + 1 }), 1000); \
                      } render() { return <b />; } }";
        let reasons = convert(source).unwrap_err();
        assert!(reasons.iter().any(|reason| {
            reason.0.contains("componentDidMount") && reason.0.contains("mount-time")
        }));
    }

    #[test]
    fn react_class_conversion_refuses_mount_listeners_reading_props() {
        let source = "import { Component } from 'react'; class View extends Component { \
                      componentDidMount() { \
                      window.addEventListener('resize', () => report(this.props.id)); \
                      } render() { return <b />; } }";
        let reasons = convert(source).unwrap_err();
        assert!(reasons.iter().any(|reason| {
            reason.0.contains("componentDidMount") && reason.0.contains("mount-time")
        }));
    }

    #[test]
    fn react_class_conversion_refuses_unmount_handlers_reading_props() {
        for call in ["this.listener()", "this.wrapper()"] {
            let source = format!(
                "import {{ Component }} from 'react'; class View extends Component {{ \
                 listener = () => report(this.props.id); wrapper = () => this.listener(); \
                 componentWillUnmount() {{ {call}; }} render() {{ return <b />; }} }}"
            );
            let reasons = convert(&source).unwrap_err();
            assert!(reasons.iter().any(|reason| {
                reason.0.contains("listener") && reason.0.contains("mount-time")
            }));
        }
    }

    #[test]
    fn react_class_conversion_refuses_unsupported_shapes() {
        for (body, reason) in [
            (
                "componentDidCatch() {} render() {}",
                "lifecycle method componentDidCatch",
            ),
            (
                "static getDerivedStateFromProps() {} render() {}",
                "lifecycle method getDerivedStateFromProps",
            ),
            (
                "static contextType = Context; render() {}",
                "member contextType",
            ),
            (
                "static defaultProps = {}; render() {}",
                "member defaultProps",
            ),
            ("refs = {}; render() {}", "member refs"),
            ("@bound f = () => {}; render() {}", "decorator"),
            ("render(a) {}", "parameterless render"),
            ("async render() {}", "unsupported signature"),
            ("render() { super.render(); }", "super outside"),
            (
                "render() { function f() { return this.props; } }",
                "uses this",
            ),
            ("render() { return this.refs.x; }", "uses this"),
            (
                "render() { this.setState((previous) => previous); }",
                "object-literal update",
            ),
            (
                "state = { x: 1 }; render() { this.setState({ x: 2 }, done); }",
                "object-literal update",
            ),
            (
                "state = { x: 1 }; render() { this.state.x++; }",
                "directly changes",
            ),
            (
                "state = { x: 1 }; render() { this.setState({ y: 2 }); }",
                "property y has no",
            ),
            (
                "state = { x: 1 }; render() { return <b>{this.state}</b>; }",
                "named state property",
            ),
            (
                "state = { x: 1, x: 2 }; render() {}",
                "State property x cannot",
            ),
            ("render() { return arguments.length; }", "arguments object"),
        ] {
            let source = format!(
                "import {{ Component }} from 'react'; class View extends Component {{ {body} }}"
            );
            let reasons = convert(&source).unwrap_err();
            assert!(
                reasons.iter().any(|entry| entry.0.contains(reason)),
                "{source}: {reasons:?}"
            );
        }
    }
}
