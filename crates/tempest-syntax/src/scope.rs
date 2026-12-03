//! Find value references that depend on bindings outside a JavaScript or TypeScript range.
use crate::TreeSnapshot;
use std::{collections::HashMap, ops::Range};
use tempest_text::Buffer;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Binding {
    Local,
    Parameter,
    Module,
    Import,
    Global,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FreeIdentifier {
    pub name: String,
    pub range: Range<usize>,
    pub binding: Binding,
    pub declaration: Option<Range<usize>>,
}

struct Declaration<'tree> {
    name: Node<'tree>,
    scope: Node<'tree>,
    binding: Binding,
    value_name: bool,
    type_name: bool,
}

pub fn free_identifiers(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
) -> Vec<FreeIdentifier> {
    value_references(tree, buffer, range, false)
}

pub(crate) fn value_references<'tree>(
    tree: &'tree TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
    include_internal_bindings: bool,
) -> Vec<FreeIdentifier> {
    references(tree, buffer, range, include_internal_bindings, false)
}

/// References in type annotations, including qualifier roots and `typeof` queries.
pub fn free_type_identifiers(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
) -> Vec<FreeIdentifier> {
    type_references(tree, buffer, range, false)
}

pub(crate) fn type_references(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
    include_internal_bindings: bool,
) -> Vec<FreeIdentifier> {
    references(tree, buffer, range, include_internal_bindings, true)
}

fn references<'tree>(
    tree: &'tree TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
    include_internal_bindings: bool,
    types: bool,
) -> Vec<FreeIdentifier> {
    let root = tree.0.root_node();
    if range.is_empty() || range.end > root.end_byte() {
        return Vec::new();
    }
    let mut references = Vec::new();
    let mut declarations: HashMap<String, Vec<Declaration<'_>>> = HashMap::new();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        if contains(&range, node)
            && if types {
                crate::class_shape::is_type_reference(node)
            } else {
                matches!(node.kind(), "identifier" | "shorthand_property_identifier")
            }
            && let Ok(name) = buffer.slice(node.byte_range())
        {
            let name = name.to_string();
            if types || is_reference(node, &name) {
                references.push((name, node));
            }
        }
        let mut record = |name: Node<'tree>, scope: Node<'tree>, binding, value_name, type_name| {
            if let Ok(text) = buffer.slice(name.byte_range()) {
                declarations
                    .entry(text.to_string())
                    .or_default()
                    .push(Declaration {
                        name,
                        scope,
                        binding,
                        value_name,
                        type_name,
                    });
            }
        };
        let declares_type = matches!(
            node.kind(),
            "class" | "class_declaration" | "abstract_class_declaration" | "enum_declaration"
        );
        declare(node, &mut |name, scope, binding| {
            record(
                name,
                scope,
                binding,
                true,
                declares_type || binding == Binding::Import,
            );
        });
        if types && let Some((name, scope)) = type_declaration(node) {
            let binding = if scope.kind() == "program" {
                Binding::Module
            } else {
                Binding::Local
            };
            record(name, scope, binding, node.kind() == "internal_module", true);
        }
        let mut cursor = node.walk();
        let children = node
            .named_children(&mut cursor)
            .filter(|node| !node.is_extra());
        // Push in source order, then reverse the new entries for a depth-first walk.
        let start = nodes.len();
        nodes.extend(children);
        nodes[start..].reverse();
    }

    references
        .into_iter()
        .filter_map(|(name, reference)| {
            let definitions = declarations
                .get(&name)
                .map(Vec::as_slice)
                .unwrap_or_default();
            if definitions
                .iter()
                .any(|declaration| declaration.name == reference)
            {
                return None;
            }
            let in_type_space = types
                && !(reference.kind() == "identifier"
                    && std::iter::successors(reference.parent(), Node::parent)
                        .find(|node| matches!(node.kind(), "type_query" | "nested_type_identifier"))
                        .is_some_and(|node| node.kind() == "type_query"));
            let binding =
                std::iter::successors(reference.parent(), Node::parent).find_map(|scope| {
                    definitions.iter().find(|declaration| {
                        declaration.scope == scope
                            && if in_type_space {
                                declaration.type_name
                            } else {
                                declaration.value_name
                            }
                    })
                });
            if !include_internal_bindings
                && binding.is_some_and(|declaration| contains(&range, declaration.name))
            {
                return None;
            }
            Some(FreeIdentifier {
                name,
                range: reference.byte_range(),
                binding: binding.map_or(Binding::Global, |declaration| declaration.binding),
                declaration: binding.map(|declaration| declaration.name.byte_range()),
            })
        })
        .collect()
}

fn contains(range: &Range<usize>, node: Node<'_>) -> bool {
    range.start <= node.start_byte() && node.end_byte() <= range.end
}

fn is_reference(node: Node<'_>, name: &str) -> bool {
    if let Some(parent) = node.parent()
        && matches!(
            parent.kind(),
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
        )
        && parent.child_by_field_name("name") == Some(node)
    {
        return parent.kind() != "jsx_closing_element"
            && !name.starts_with(|c: char| c.is_ascii_lowercase())
            && !name.contains('-');
    }
    !std::iter::successors(node.parent(), Node::parent).any(|parent| {
        matches!(
            parent.kind(),
            "import_statement"
                | "import_alias"
                | "export_specifier"
                | "type_annotation"
                | "jsx_closing_element"
        )
    })
}

pub(crate) fn function(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "arrow_function"
            | "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

fn lexical_scope(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "program" | "statement_block" | "switch_body" | "for_statement" | "for_in_statement"
    ) || function(node)
}

fn type_declaration(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let scope = match node.kind() {
        "type_parameter" => node.parent()?.parent()?,
        "type_alias_declaration" | "interface_declaration" | "internal_module" => {
            std::iter::successors(node.parent(), Node::parent).find(|node| lexical_scope(*node))?
        }
        _ => return None,
    };
    Some((node.child_by_field_name("name")?, scope))
}

/// Type bindings visible at a reference but lost when moving to module scope.
pub fn local_type_names_at(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> Vec<String> {
    let Some(node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte + 1)
    else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for scope in
        std::iter::successors(Some(node), Node::parent).take_while(|node| node.kind() != "program")
    {
        let list = scope
            .child_by_field_name("type_parameters")
            .or_else(|| lexical_scope(scope).then_some(scope));
        if let Some(list) = list {
            for child in list.named_children(&mut list.walk()) {
                let name = type_declaration(child)
                    .and_then(|(name, declared_in)| (declared_in == scope).then_some(name))
                    .or_else(|| {
                        (lexical_scope(scope)
                            && matches!(
                                child.kind(),
                                "class_declaration"
                                    | "abstract_class_declaration"
                                    | "enum_declaration"
                            ))
                        .then(|| child.child_by_field_name("name"))
                        .flatten()
                    });
                if let Some(name) = name
                    && let Ok(text) = buffer.slice(name.byte_range())
                {
                    names.push(text.to_string());
                }
            }
        }
    }
    names
}

fn declare<'tree>(node: Node<'tree>, record: &mut impl FnMut(Node<'tree>, Node<'tree>, Binding)) {
    let mut scoped = |pattern: Node<'tree>, scope: Node<'tree>, kind| {
        let kind = if scope.kind() == "program" && kind == Binding::Local {
            Binding::Module
        } else {
            kind
        };
        bindings(pattern, &mut |name| record(name, scope, kind));
    };
    let field = |name| node.child_by_field_name(name);
    let ancestors = || std::iter::successors(node.parent(), Node::parent);
    let lexical = || ancestors().find(|node| lexical_scope(*node));
    match node.kind() {
        "variable_declarator" => {
            let var = node
                .parent()
                .is_some_and(|parent| parent.kind() == "variable_declaration");
            let scope = if var {
                ancestors().find(|node| node.kind() == "program" || function(*node))
            } else {
                lexical()
            };
            if let (Some(name), Some(scope)) = (field("name"), scope) {
                scoped(name, scope, Binding::Local);
            }
        }
        "for_in_statement" => {
            let scope = match field("kind").map(|kind| kind.kind()) {
                Some("var") => ancestors().find(|node| node.kind() == "program" || function(*node)),
                Some("let" | "const") => Some(node),
                _ => None,
            };
            if let (Some(name), Some(scope)) = (field("left"), scope) {
                scoped(name, scope, Binding::Local);
            }
        }
        "class_declaration"
        | "abstract_class_declaration"
        | "function_declaration"
        | "generator_function_declaration"
        | "function_signature"
        | "enum_declaration" => {
            if let (Some(name), Some(scope)) = (field("name"), lexical()) {
                scoped(name, scope, Binding::Local);
            }
        }
        "class" | "function_expression" | "generator_function" => {
            if let Some(name) = field("name") {
                scoped(name, node, Binding::Local);
            }
        }
        _ => {}
    }
    if function(node) || node.kind() == "catch_clause" {
        if let Some(parameters) = field("parameters").or_else(|| field("parameter")) {
            scoped(parameters, node, Binding::Parameter);
        }
    }
    let import_name = match node.kind() {
        "import_specifier" => field("alias").or_else(|| field("name")),
        "import_clause" | "namespace_import" | "import_require_clause" | "import_alias" => node
            .named_children(&mut node.walk())
            .find(|child| child.kind() == "identifier"),
        _ => None,
    };
    if let Some(name) = import_name
        && let Some(scope) = lexical()
    {
        scoped(name, scope, Binding::Import);
    }
}

pub(crate) fn is_binding_name(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), Node::parent).any(|ancestor| {
        let mut binding = false;
        declare(ancestor, &mut |name, _, _| binding |= node == name);
        binding
    })
}

fn bindings<'tree>(node: Node<'tree>, record: &mut impl FnMut(Node<'tree>)) {
    let field = match node.kind() {
        "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
            record(node);
            return;
        }
        "required_parameter" | "optional_parameter" => node
            .child_by_field_name("pattern")
            .or_else(|| node.child_by_field_name("name")),
        "pair_pattern" => node.child_by_field_name("value"),
        "assignment_pattern" | "object_assignment_pattern" => node.child_by_field_name("left"),
        "formal_parameters" | "array_pattern" | "object_pattern" | "rest_pattern" => {
            for child in node.named_children(&mut node.walk()) {
                bindings(child, record);
            }
            return;
        }
        _ => None,
    };
    if let Some(field) = field {
        bindings(field, record);
    }
}

pub(crate) fn function_parameter_bindings(function: Node<'_>, buffer: &Buffer) -> Vec<String> {
    let mut names = Vec::new();
    declare(function, &mut |name, _, binding| {
        if binding == Binding::Parameter
            && let Ok(text) = buffer.slice(name.byte_range())
        {
            names.push(text.to_string());
        }
    });
    names
}

pub(crate) fn function_body_bindings(function: Node<'_>, buffer: &Buffer) -> Vec<String> {
    let Some(body) = function.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut nodes = vec![body];
    while let Some(node) = nodes.pop() {
        declare(node, &mut |name, scope, _| {
            if (scope == function || scope == body)
                && let Ok(text) = buffer.slice(name.byte_range())
            {
                names.push(text.to_string());
            }
        });
        if !self::function(node) {
            nodes.extend(
                node.named_children(&mut node.walk())
                    .filter(|child| !child.is_extra()),
            );
        }
    }
    names
}

pub fn declared_names(tree: &TreeSnapshot, buffer: &Buffer, range: &Range<usize>) -> Vec<String> {
    let mut names = Vec::new();
    let mut nodes = vec![tree.0.root_node()];
    while let Some(node) = nodes.pop() {
        declare(node, &mut |name, _, _| {
            if contains(range, name)
                && let Ok(text) = buffer.slice(name.byte_range())
            {
                names.push(text.to_string());
            }
        });
        nodes.extend(node.named_children(&mut node.walk()).filter(|child| {
            child.start_byte() < range.end && range.start < child.end_byte() && !child.is_extra()
        }));
    }
    names
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReactReadKind {
    Props,
    State,
    ThisMember,
    This,
    Super,
    Hook,
}

#[derive(Debug)]
pub(crate) struct ReactRead {
    pub kind: ReactReadKind,
    pub range: Range<usize>,
    pub name: Range<usize>,
    pub from_this: bool,
}

/// Read member paths as units so extracting `props.title` captures its value rather than
/// the whole props object. Match the actual parameter declaration, including shadowing.
pub(crate) fn react_reads(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    range: &Range<usize>,
    props: Option<&Range<usize>>,
    references: &[FreeIdentifier],
    imported_hook: impl Fn(Node<'_>, Node<'_>) -> bool,
) -> Vec<ReactRead> {
    let mut reads = Vec::new();
    let mut nodes: Vec<_> = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
        .into_iter()
        .collect();
    while let Some(node) = nodes.pop() {
        if contains(range, node) {
            if node.kind() == "call_expression"
                && let Some(callee) = node.child_by_field_name("function")
                && let Some(name) = hook_name(callee, buffer, &imported_hook)
            {
                reads.push(ReactRead {
                    kind: ReactReadKind::Hook,
                    range: node.byte_range(),
                    name: name.byte_range(),
                    from_this: false,
                });
            }
            if let Some(read) = member_read(node, buffer, props, references) {
                reads.push(read);
                continue;
            }
            if matches!(node.kind(), "this" | "super") {
                reads.push(ReactRead {
                    kind: if node.kind() == "this" {
                        ReactReadKind::This
                    } else {
                        ReactReadKind::Super
                    },
                    range: node.byte_range(),
                    name: node.byte_range(),
                    from_this: node.kind() == "this",
                });
            }
        }
        let start = nodes.len();
        nodes.extend(node.named_children(&mut node.walk()).filter(|child| {
            child.start_byte() < range.end
                && range.start < child.end_byte()
                && !child.is_extra()
                && child.kind() != "jsx_closing_element"
        }));
        nodes[start..].reverse();
    }
    reads
}

fn member_read(
    node: Node<'_>,
    buffer: &Buffer,
    props: Option<&Range<usize>>,
    references: &[FreeIdentifier],
) -> Option<ReactRead> {
    if node.kind() != "member_expression" || node.child_by_field_name("optional_chain").is_some() {
        return None;
    }
    let object = node.child_by_field_name("object")?;
    let name = node.child_by_field_name("property")?;
    let kind = match object.kind() {
        "identifier"
            if props.is_some()
                && references.iter().any(|reference| {
                    reference.range == object.byte_range()
                        && reference.declaration.as_ref() == props
                }) =>
        {
            ReactReadKind::Props
        }
        "member_expression"
            if object.child_by_field_name("optional_chain").is_none()
                && object
                    .child_by_field_name("object")
                    .is_some_and(|outer| outer.kind() == "this") =>
        {
            let property = object.child_by_field_name("property")?;
            match buffer
                .slice(property.byte_range())
                .ok()?
                .to_string()
                .as_str()
            {
                "props" => ReactReadKind::Props,
                "state" => ReactReadKind::State,
                _ => return None,
            }
        }
        "this" => ReactReadKind::ThisMember,
        _ => return None,
    };
    Some(ReactRead {
        kind,
        range: node.byte_range(),
        name: name.byte_range(),
        from_this: object.kind() != "identifier",
    })
}

fn hook_name<'tree>(
    mut callee: Node<'tree>,
    buffer: &Buffer,
    imported_hook: &impl Fn(Node<'tree>, Node<'tree>) -> bool,
) -> Option<Node<'tree>> {
    while matches!(
        callee.kind(),
        "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
    ) {
        callee = callee
            .named_children(&mut callee.walk())
            .find(|node| !node.is_extra())?;
    }
    let name = match callee.kind() {
        "identifier" => callee,
        "member_expression" => callee.child_by_field_name("property")?,
        "subscript_expression" => callee
            .child_by_field_name("index")
            .filter(|index| index.kind() == "string")?,
        _ => return None,
    };
    (imported_hook(callee, name)
        || buffer
            .slice(name.byte_range())
            .ok()
            .is_some_and(|text| is_hook_name(text.to_string().trim_matches(['"', '\'']))))
    .then_some(name)
}

fn is_hook_name(name: &str) -> bool {
    name.strip_prefix("use")
        .and_then(|suffix| suffix.chars().next())
        .is_some_and(|first| first.is_ascii_uppercase())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InlineLines {
    pub key_line: u32,
    pub lines: Vec<(u32, Vec<String>)>,
}

/// Return the value names on zero-based lines through the line at `paused_byte`.
pub fn inline_value_lines(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    paused_byte: usize,
) -> Option<InlineLines> {
    const MODULE_LOOKBACK: usize = 50;
    const MAX_LINES: usize = 400;
    const MAX_NAMES: usize = 5;

    let root = tree.0.root_node();
    if paused_byte > buffer.len_bytes() || root.end_byte() != buffer.len_bytes() {
        return None;
    }

    let paused = root.named_descendant_for_byte_range(
        paused_byte,
        paused_byte.saturating_add(1).min(buffer.len_bytes()),
    );
    let enclosing = std::iter::successors(paused, Node::parent).find(|node| function(*node));
    let paused_line = buffer.byte_to_line(paused_byte);
    u32::try_from(paused_line).ok()?;
    let key_line = enclosing.map_or_else(
        || paused_line.saturating_sub(MODULE_LOOKBACK),
        |node| node.start_position().row,
    );
    let start_line = key_line.max(paused_line.saturating_sub(MAX_LINES - 1));
    let range = buffer.line_to_byte(start_line)..buffer.line_to_byte(paused_line + 1);

    // Count declarations throughout the paused function, even outside the displayed lines.
    // Nested function bodies belong to other frames.
    let search = enclosing.map_or_else(|| range.clone(), |node| node.byte_range());
    let mut declarations = HashMap::<String, usize>::new();
    let mut occurrences = Vec::new();
    let mut nodes = vec![enclosing.unwrap_or(root)];
    while let Some(node) = nodes.pop() {
        let nested = function(node) && Some(node) != enclosing;
        let mut record = |name: Node<'_>, reference: bool| {
            let displayed = contains(&range, name);
            let declaration = !reference && enclosing.is_some();
            if (displayed || declaration)
                && let Ok(text) = buffer.slice(name.byte_range())
            {
                let text = text.to_string();
                if declaration {
                    *declarations.entry(text.clone()).or_default() += 1;
                }
                if displayed && (!reference || is_reference(name, &text)) {
                    occurrences.push((name.start_byte(), name.start_position().row as u32, text));
                }
            }
        };
        declare(node, &mut |name, scope, _| {
            // A nested function declaration binds its name in the enclosing scope.
            if !nested || scope != node {
                record(name, false);
            }
        });
        if nested {
            continue;
        }
        if matches!(node.kind(), "identifier" | "shorthand_property_identifier")
            && !crate::class_shape::is_type_reference(node)
        {
            record(node, true);
        }

        let mut cursor = node.walk();
        if cursor.goto_first_child_for_byte(search.start).is_some() {
            loop {
                let child = cursor.node();
                if child.start_byte() >= search.end {
                    break;
                }
                if child.is_named() && !child.is_extra() {
                    nodes.push(child);
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }
    }

    occurrences.sort_unstable_by_key(|(byte, _, _)| *byte);
    let mut lines: Vec<(u32, Vec<String>)> = Vec::new();
    for (_, line, name) in occurrences {
        if declarations.get(&name).is_some_and(|count| *count > 1) {
            continue;
        }
        if lines.last().is_none_or(|(previous, _)| *previous != line) {
            lines.push((line, Vec::new()));
        }
        let (_, names) = lines.last_mut().unwrap();
        if names.len() < MAX_NAMES && !names.contains(&name) {
            names.push(name);
        }
    }
    Some(InlineLines {
        key_line: key_line as u32,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use std::path::Path;

    fn check(path: &str, source: &str, expression: &str, expected: &[(&str, Binding)]) {
        let buffer = Buffer::new(source);
        let syntax =
            SyntaxState::new(language_for_path(Path::new(path)).unwrap(), &buffer).unwrap();
        let start = source.rfind(expression).unwrap();
        let identifiers =
            free_identifiers(&syntax.snapshot(), &buffer, start..start + expression.len());
        assert!(
            identifiers
                .iter()
                .all(|id| source.get(id.range.clone()) == Some(id.name.as_str()))
        );
        assert_eq!(
            identifiers
                .iter()
                .map(|id| (id.name.as_str(), id.binding))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn scope_resolves_method_bindings_imports_module_names_and_globals() {
        check(
            "main.ts",
            "import base, { one as imported } from './base';\n\
             const offset = 1; class Value {} function make() {}\n\
             class Widget { run(parameter: number) { const { local } = base;\n\
                 return local + parameter + offset + imported + make() + new Value() + Math.PI; } }",
            "local + parameter + offset + imported + make() + new Value() + Math.PI",
            &[
                ("local", Binding::Local),
                ("parameter", Binding::Parameter),
                ("offset", Binding::Module),
                ("imported", Binding::Import),
                ("make", Binding::Module),
                ("Value", Binding::Module),
                ("Math", Binding::Global),
            ],
        );
    }

    #[test]
    fn scope_handles_shadowing_catch_and_function_scoped_var() {
        check(
            "main.js",
            "const seed = 1; function run(seed) {\n\
               if (seed) { var leaked = 2; let hidden = 3; }\n\
               try {} catch ({ message: seed }) { const data = { seed };\n\
                  return data + seed + leaked + hidden; } }",
            "data + seed + leaked + hidden",
            &[
                ("data", Binding::Local),
                ("seed", Binding::Parameter),
                ("leaked", Binding::Local),
                ("hidden", Binding::Global),
            ],
        );
    }

    #[test]
    fn scope_omits_bindings_inside_the_selected_range_and_keeps_defaults() {
        check(
            "main.ts",
            "const fallback = 2; function run(outer: number) {\n\
                 return (({ item = fallback }: { item?: number }) => { const inner = item; return inner + outer; }); }",
            "({ item = fallback }: { item?: number }) => { const inner = item; return inner + outer; }",
            &[("fallback", Binding::Module), ("outer", Binding::Parameter)],
        );
    }

    fn inline_lines(path: &str, source: &str, paused: &str) -> InlineLines {
        let buffer = Buffer::new(source);
        let syntax =
            SyntaxState::new(language_for_path(Path::new(path)).unwrap(), &buffer).unwrap();
        inline_value_lines(&syntax.snapshot(), &buffer, source.find(paused).unwrap()).unwrap()
    }

    fn names(lines: &InlineLines) -> Vec<(u32, Vec<&str>)> {
        lines
            .lines
            .iter()
            .map(|(row, names)| (*row, names.iter().map(String::as_str).collect()))
            .collect()
    }

    #[test]
    fn inline_lines_cover_the_function_start_through_the_paused_line() {
        let lines = inline_lines(
            "main.ts",
            "const before = 0;\nfunction run(initial: number) {\n  const delta = 2;\n  return initial + delta;\n  const after = 3;\n}",
            "return initial",
        );
        assert_eq!(lines.key_line, 1);
        assert_eq!(
            names(&lines),
            [
                (1, vec!["run", "initial"]),
                (2, vec!["delta"]),
                (3, vec!["initial", "delta"]),
            ]
        );
    }

    #[test]
    fn inline_lines_include_declared_names_and_parameters() {
        let lines = inline_lines(
            "main.ts",
            "function add({left, right: amount}: Pair, extra = fallback) {\n  const total = left + amount + extra + left;\n  return total;\n}",
            "return total",
        );
        assert_eq!(
            names(&lines),
            [
                (0, vec!["add", "left", "amount", "extra", "fallback"]),
                (1, vec!["total", "left", "amount", "extra"]),
                (2, vec!["total"]),
            ]
        );
    }

    #[test]
    fn inline_lines_exclude_property_names_keys_and_type_positions() {
        let lines = inline_lines(
            "main.ts",
            "function main(input: Schema.Item) {\n  type T = typeof schemaInstance;\n  const item: T = { key: input.member, input, computed: input[index] };\n  return item;\n}",
            "return item",
        );
        assert_eq!(
            names(&lines),
            [
                (0, vec!["main", "input"]),
                (2, vec!["item", "input", "index"]),
                (3, vec!["item"]),
            ]
        );
    }

    #[test]
    fn inline_lines_skip_identifiers_inside_nested_functions() {
        let source = "function outer(input) {\n  function nested(privateValue) {\n    const hidden = privateValue;\n    return hidden;\n  }\n  const callback = () => input + closureOnly;\n  return input + callback();\n}";
        let outer = inline_lines("main.js", source, "return input");
        assert_eq!(outer.key_line, 0);
        assert_eq!(
            names(&outer),
            [
                (0, vec!["outer", "input"]),
                (1, vec!["nested"]),
                (5, vec!["callback"]),
                (6, vec!["input", "callback"]),
            ]
        );
        let nested = inline_lines("main.js", source, "return hidden");
        assert_eq!(nested.key_line, 1);
        assert_eq!(
            names(&nested),
            [
                (1, vec!["nested", "privateValue"]),
                (2, vec!["hidden", "privateValue"]),
                (3, vec!["hidden"]),
            ]
        );
    }

    #[test]
    fn inline_lines_at_module_level_use_the_50_lines_above() {
        let mut source = (0..60)
            .map(|row| format!("useValue(line{row});\n"))
            .collect::<String>();
        source.push_str("useValue(paused);\nafter();\n");
        let lines = inline_lines("main.js", &source, "paused");
        assert_eq!(lines.key_line, 10);
        assert_eq!(lines.lines.len(), 51);
        let names = names(&lines);
        assert_eq!(names.first(), Some(&(10, vec!["useValue", "line10"])));
        assert_eq!(names.last(), Some(&(60, vec!["useValue", "paused"])));
    }

    #[test]
    fn inline_lines_are_capped_at_400_lines_and_5_names_per_line() {
        let mut source = String::from("function long() {\n");
        for row in 1..=420 {
            source.push_str(&format!("  useValue(line{row}, a, a, b, c, d, e);\n"));
        }
        source.push_str("  return paused;\n}\n");
        let lines = inline_lines("main.js", &source, "return paused");
        assert_eq!(lines.key_line, 0);
        assert_eq!(lines.lines.len(), 400);
        let names = names(&lines);
        assert_eq!(
            names.first(),
            Some(&(22, vec!["useValue", "line22", "a", "b", "c"]))
        );
        assert_eq!(names.last(), Some(&(421, vec!["paused"])));
    }

    #[test]
    fn inline_lines_work_in_tsx_and_plain_js() {
        let tsx = inline_lines(
            "main.tsx",
            "const render = (props: Props) => {\n  return <div><Widget value={props.value} /></div>;\n};",
            "return <div>",
        );
        assert_eq!(
            names(&tsx),
            [(0, vec!["props"]), (1, vec!["Widget", "props"])]
        );
        let js = inline_lines(
            "main.js",
            "const before = outside;\nconst render = item => item.label;\n",
            "item.label",
        );
        assert_eq!(js.key_line, 1);
        assert_eq!(names(&js), [(1, vec!["item"])]);
    }
}
