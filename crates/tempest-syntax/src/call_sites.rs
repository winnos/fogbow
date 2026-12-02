//! Syntax and byte ranges used by Change Signature.
use std::{collections::HashMap, fmt, ops::Range};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{
    TreeSnapshot,
    class_shape::{MemberKind, Parameter, class_at, parameter},
    declaration::preceding_jsdoc,
    scope::{self, Binding},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Function,
    Method,
    Arrow,
    Constructor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub kind: Kind,
    pub name: Range<usize>,
    pub symbol: Range<usize>,
    pub default_export: bool,
    pub declaration: Range<usize>,
    pub parameters_range: Range<usize>,
    pub parameters: Vec<Parameter>,
    pub return_type: Option<Range<usize>>,
    pub jsdoc: Option<JsDoc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoDeclaration,
    Overload,
    Rest,
    Binding,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDeclaration => {
                "Place the caret on a function, method, const arrow or constructor."
            }
            Self::Overload => "Change Signature cannot rewrite overloaded declarations.",
            Self::Rest => "Change Signature cannot rewrite signatures with rest parameters.",
            Self::Binding => "Change Signature requires named parameters.",
        })
    }
}

pub fn signature_at(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Result<Signature, Refusal> {
    let node = node_at(tree, byte).ok_or(Refusal::NoDeclaration)?;
    for node in std::iter::successors(Some(node), Node::parent) {
        let name = node.child_by_field_name("name");
        match node.kind() {
            "function_signature" => {
                return Err(Refusal::Overload);
            }
            "function_declaration" | "generator_function_declaration" => {
                let name = name.ok_or(Refusal::NoDeclaration)?;
                check_overload(node, name, buffer, "function_signature")?;
                return read(node, node, name, name, Kind::Function, buffer);
            }
            "variable_declarator" => {
                if let (Some(name), Some(arrow), Some(parent)) =
                    (name, node.child_by_field_name("value"), node.parent())
                    && arrow.kind() == "arrow_function"
                    && name.kind() == "identifier"
                    && parent.child(0).is_some_and(|token| token.kind() == "const")
                {
                    return read(arrow, parent, name, name, Kind::Arrow, buffer);
                }
            }
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                return read_method(tree, buffer, node);
            }
            "class_declaration" | "abstract_class_declaration" => {
                if name.is_some_and(|name| name.start_byte() <= byte && byte <= name.end_byte())
                    && let Some(body) = node.child_by_field_name("body")
                    && let Some(constructor) =
                        body.named_children(&mut body.walk()).find(|member| {
                            member.child_by_field_name("name").is_some_and(|name| {
                                text(buffer, name.byte_range()) == "constructor"
                            })
                        })
                {
                    if constructor.kind() != "method_definition" {
                        return Err(Refusal::Overload);
                    }
                    return read_method(tree, buffer, constructor);
                }
            }
            _ => {}
        }
    }
    Err(Refusal::NoDeclaration)
}

fn read_method(tree: &TreeSnapshot, buffer: &Buffer, node: Node<'_>) -> Result<Signature, Refusal> {
    let name = node
        .child_by_field_name("name")
        .filter(|name| name.kind() == "property_identifier")
        .ok_or(Refusal::NoDeclaration)?;
    if node
        .parent()
        .is_some_and(|parent| parent.kind() == "object")
        && !node
            .children(&mut node.walk())
            .any(|child| matches!(child.kind(), "get" | "set"))
    {
        return read(node, node, name, name, Kind::Method, buffer);
    }
    let shape = class_at(tree, buffer, name.start_byte()).ok_or(Refusal::NoDeclaration)?;
    let member = shape
        .members
        .iter()
        .find(|member| member.range.start == node.start_byte())
        .ok_or(Refusal::NoDeclaration)?;
    if shape
        .members
        .iter()
        .filter(|other| {
            other.kind == member.kind
                && other.modifiers.is_static == member.modifiers.is_static
                && other
                    .name
                    .as_ref()
                    .zip(member.name.as_ref())
                    .is_some_and(|(other, current)| other.text == current.text)
        })
        .count()
        > 1
    {
        return Err(Refusal::Overload);
    }
    let (kind, symbol) = match member.kind {
        MemberKind::Method => (Kind::Method, name),
        MemberKind::Constructor => {
            let class = node
                .parent()
                .and_then(|body| body.parent())
                .and_then(|class| class.child_by_field_name("name"))
                .ok_or(Refusal::NoDeclaration)?;
            (Kind::Constructor, class)
        }
        _ => return Err(Refusal::NoDeclaration),
    };
    read(node, node, name, symbol, kind, buffer)
}

fn declaration_wrapper(mut node: Node<'_>) -> Node<'_> {
    while let Some(parent) = node.parent()
        && matches!(parent.kind(), "export_statement" | "ambient_declaration")
    {
        node = parent;
    }
    node
}

fn check_overload(
    node: Node<'_>,
    name: Node<'_>,
    buffer: &Buffer,
    signature_kind: &str,
) -> Result<(), Refusal> {
    let declaration = declaration_wrapper(node);
    let Some(parent) = declaration.parent() else {
        return Ok(());
    };
    let name = text(buffer, name.byte_range());
    if parent.named_children(&mut parent.walk()).any(|sibling| {
        let sibling = sibling
            .child_by_field_name("declaration")
            .unwrap_or(sibling);
        sibling.kind() == signature_kind
            && sibling
                .child_by_field_name("name")
                .is_some_and(|other| text(buffer, other.byte_range()) == name)
    }) {
        return Err(Refusal::Overload);
    }
    Ok(())
}

fn node_at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    let root = tree.0.root_node();
    if byte >= root.end_byte() {
        return None;
    }
    root.named_descendant_for_byte_range(byte, byte + 1)
}

fn read(
    node: Node<'_>,
    declaration: Node<'_>,
    name: Node<'_>,
    symbol: Node<'_>,
    kind: Kind,
    buffer: &Buffer,
) -> Result<Signature, Refusal> {
    let (parameters_range, parameters) = if let Some(list) = node.child_by_field_name("parameters")
    {
        if list.has_error() {
            return Err(Refusal::NoDeclaration);
        }
        (
            list.byte_range(),
            list.named_children(&mut list.walk())
                .filter(|child| !child.is_extra())
                .map(|child| parameter(child, buffer))
                .collect::<Vec<_>>(),
        )
    } else if let Some(single) = node.child_by_field_name("parameter") {
        (single.byte_range(), vec![parameter(single, buffer)])
    } else {
        return Err(Refusal::NoDeclaration);
    };
    if parameters.iter().any(|item| item.rest) {
        return Err(Refusal::Rest);
    }
    if parameters
        .iter()
        .any(|item| item.name.as_ref().is_none_or(|name| name.text == "this"))
    {
        return Err(Refusal::Binding);
    }
    Ok(Signature {
        kind,
        name: name.byte_range(),
        symbol: symbol.byte_range(),
        default_export: kind != Kind::Method && is_default_export(symbol, buffer),
        declaration: node.byte_range(),
        parameters_range,
        parameters,
        return_type: node
            .child_by_field_name("return_type")
            .map(|node| node.byte_range()),
        jsdoc: preceding_jsdoc(declaration_wrapper(declaration), buffer)
            .map(|node| read_jsdoc(node, buffer)),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsDoc {
    pub range: Range<usize>,
    pub params: Vec<JsDocParam>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsDocParam {
    pub row: Range<usize>,
    pub tag_start: usize,
    pub ty: Option<Range<usize>>,
    pub name: Range<usize>,
    /// The parameter name, without JSDoc's optional or default syntax.
    pub binding: String,
}

fn is_default_export(symbol: Node<'_>, buffer: &Buffer) -> bool {
    let root = std::iter::successors(Some(symbol), Node::parent)
        .last()
        .unwrap();
    let name = text(buffer, symbol.byte_range());
    root.named_children(&mut root.walk()).any(|statement| {
        if statement.kind() != "export_statement" {
            return false;
        }
        if statement
            .children(&mut statement.walk())
            .any(|child| child.kind() == "default")
        {
            return statement
                .child_by_field_name("declaration")
                .is_some_and(|declaration| {
                    declaration.child_by_field_name("name") == Some(symbol)
                })
                || statement.child_by_field_name("value").is_some_and(|value| {
                    value.kind() == "identifier" && text(buffer, value.byte_range()) == name
                });
        }
        statement
            .named_children(&mut statement.walk())
            .any(|clause| {
                clause.kind() == "export_clause"
                    && statement.child_by_field_name("source").is_none()
                    && clause.named_children(&mut clause.walk()).any(|specifier| {
                        specifier
                            .child_by_field_name("name")
                            .is_some_and(|local| text(buffer, local.byte_range()) == name)
                            && specifier
                                .child_by_field_name("alias")
                                .is_some_and(|alias| text(buffer, alias.byte_range()) == "default")
                    })
            })
    })
}

fn signature_function<'tree>(
    tree: &'tree TreeSnapshot,
    signature: &Signature,
) -> Option<Node<'tree>> {
    std::iter::successors(node_at(tree, signature.declaration.start), Node::parent)
        .find(|node| scope::function(*node) && node.byte_range() == signature.declaration)
}

pub fn body_range(tree: &TreeSnapshot, signature: &Signature) -> Option<Range<usize>> {
    signature_function(tree, signature)?
        .child_by_field_name("body")
        .map(|body| body.byte_range())
}

pub fn body_bindings(tree: &TreeSnapshot, buffer: &Buffer, signature: &Signature) -> Vec<String> {
    signature_function(tree, signature).map_or_else(Vec::new, |function| {
        scope::function_body_bindings(function, buffer)
    })
}

/// Parameter indexes for default values that reference a later parameter.
pub fn forward_default_dependencies(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    signature: &Signature,
) -> Vec<(usize, usize)> {
    let references =
        scope::value_references(tree, buffer, signature.parameters_range.clone(), true);
    let mut dependencies = Vec::new();
    for reference in references {
        if reference.binding != Binding::Parameter {
            continue;
        }
        let Some(declaration) = reference.declaration else {
            continue;
        };
        let Some(later) = signature.parameters.iter().position(|parameter| {
            parameter
                .name
                .as_ref()
                .is_some_and(|name| name.range == declaration)
        }) else {
            continue;
        };
        let Some(earlier) = signature.parameters[..later].iter().position(|parameter| {
            parameter.initializer.as_ref().is_some_and(|range| {
                range.start <= reference.range.start && reference.range.end <= range.end
            })
        }) else {
            continue;
        };
        if !dependencies.contains(&(earlier, later)) {
            dependencies.push((earlier, later));
        }
    }
    dependencies
}

fn text(buffer: &Buffer, range: Range<usize>) -> String {
    buffer.slice(range).unwrap().to_string()
}

pub(crate) fn read_jsdoc(node: Node<'_>, buffer: &Buffer) -> JsDoc {
    let range = node.byte_range();
    let comment = text(buffer, range.clone());
    let mut start = range.start;
    let mut params: Vec<JsDocParam> = Vec::new();
    let mut continuation = false;
    for raw in comment.split_inclusive('\n') {
        let line_start = start;
        start += raw.len();
        let line = raw.strip_suffix("*/").unwrap_or(raw);
        let content = line
            .trim_start()
            .trim_start_matches("/**")
            .trim_start_matches('*')
            .trim_start();
        let Some(value) = content
            .strip_prefix("@param")
            .filter(|value| value.starts_with(char::is_whitespace))
        else {
            if continuation
                && !content.trim_start().starts_with('@')
                && raw == line
                && let Some(last) = params.last_mut()
            {
                last.row.end = start;
            } else {
                continuation = false;
            }
            continue;
        };
        let tag_start = line_start + line.len() - content.len();
        let row_start = if line_start == range.start {
            tag_start
        } else {
            line_start
        };
        let row = row_start..line_start + line.len();
        let mut name = value.trim_start();
        let mut ty = None;
        if let Some(mut rest) = name.strip_prefix('{') {
            let mut depth = 1;
            while let Some(at) = rest.find(['{', '}']) {
                depth += if rest.as_bytes()[at] == b'{' { 1 } else { -1 };
                rest = &rest[at + 1..];
                if depth == 0 {
                    break;
                }
            }
            if depth > 0 {
                continue;
            }
            let from = line.len() - name.len() + line_start + 1;
            let to = line.len() - rest.len() + line_start - 1;
            ty = Some(from..to);
            name = rest.trim_start();
        }
        name = name.strip_prefix('[').unwrap_or(name);
        let binding = name
            .split(['=', ']', ' ', '\t', '\n', '\r', '*'])
            .next()
            .unwrap_or_default();
        if !binding.is_empty() {
            let offset = line.len() - name.len() + line_start;
            params.push(JsDocParam {
                row,
                tag_start,
                ty,
                name: offset..offset + binding.len(),
                binding: binding.into(),
            });
            continuation = true;
        }
    }
    JsDoc { range, params }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arguments {
    /// The range inside the parentheses, or the insertion point after a bare `new` expression.
    pub range: Range<usize>,
    pub items: Vec<Range<usize>>,
    pub effectful_items: Vec<usize>,
    pub parenthesized: bool,
    pub trailing_comment: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    Call { arguments: Arguments },
    New { arguments: Arguments },
    Ignore,
    Unsafe(&'static str),
}

pub fn invocation_at(tree: &TreeSnapshot, byte: usize) -> Option<usize> {
    let node = node_at(tree, byte).or_else(|| node_at(tree, byte.checked_sub(1)?))?;
    std::iter::successors(Some(node), Node::parent).find_map(|node| {
        let callee = callee(node)?;
        let name = if callee.kind() == "member_expression" {
            callee.child_by_field_name("property")?
        } else {
            callee
        };
        (matches!(
            name.kind(),
            "identifier" | "property_identifier" | "private_property_identifier"
        ) && name.start_byte() <= byte
            && byte <= name.end_byte())
        .then(|| name.start_byte())
    })
}

fn callee(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "call_expression" => node.child_by_field_name("function"),
        "new_expression" => node.child_by_field_name("constructor"),
        _ => None,
    }
}

pub fn reference_names_callable(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    reference: &Range<usize>,
    name: &str,
) -> bool {
    node_at(tree, reference.start).is_some_and(|node| {
        node.byte_range() == *reference
            && matches!(
                node.kind(),
                "identifier" | "property_identifier" | "private_property_identifier"
            )
            && text(buffer, node.byte_range()) == name
    })
}

/// Module and exported name at an imported callable's use site.
pub struct CallableImport {
    pub specifier: String,
    pub name: String,
    pub aliased: bool,
}

pub fn callable_imports(
    tree: &TreeSnapshot,
    buffer: &Buffer,
) -> HashMap<Range<usize>, CallableImport> {
    let range = tree.0.root_node().byte_range();
    scope::value_references(tree, buffer, range, true)
        .into_iter()
        .filter_map(|reference| {
            if reference.binding != Binding::Import {
                return None;
            }
            let import = node_at(tree, reference.declaration?.start)?.parent()?;
            let (range, name, aliased) = match import.kind() {
                "import_clause" => (reference.range, "default".into(), true),
                "import_specifier" => {
                    let name = import.child_by_field_name("name")?;
                    let name = text(buffer, name.byte_range())
                        .trim_matches(['"', '\''])
                        .to_owned();
                    let aliased =
                        name == "default" || import.child_by_field_name("alias").is_some();
                    (reference.range, name, aliased)
                }
                "namespace_import" => {
                    let object = node_at(tree, reference.range.start)?;
                    let member = object.parent()?;
                    if member.kind() != "member_expression"
                        || member.child_by_field_name("object") != Some(object)
                    {
                        return None;
                    }
                    let property = member.child_by_field_name("property")?;
                    (
                        property.byte_range(),
                        text(buffer, property.byte_range()),
                        true,
                    )
                }
                _ => return None,
            };
            let statement = std::iter::successors(Some(import), Node::parent)
                .find(|node| node.kind() == "import_statement")?;
            let source = statement.child_by_field_name("source")?;
            let specifier = text(buffer, source.byte_range());
            let specifier = specifier.get(1..specifier.len().checked_sub(1)?)?;
            Some((
                range,
                CallableImport {
                    specifier: specifier.to_owned(),
                    name,
                    aliased,
                },
            ))
        })
        .collect()
}

pub fn call_at(tree: &TreeSnapshot, buffer: &Buffer, reference: Range<usize>) -> Site {
    let Some(mut node) = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(reference.start, reference.end)
    else {
        return Site::Unsafe("The reference no longer matches the source.");
    };
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "import_specifier" | "import_clause" | "namespace_import" | "export_specifier"
            | "namespace_export" | "type_query" => return Site::Ignore,
            "method_definition" | "method_signature" | "abstract_method_signature"
                if parent.child_by_field_name("name") == Some(node) =>
            {
                return Site::Unsafe(
                    "An overriding or implementing method needs a manual signature update.",
                );
            }
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                if parent.child_by_field_name("name") == Some(node) =>
            {
                return Site::Unsafe("A JSX usage needs a manual update.");
            }
            "subscript_expression" => {
                return Site::Unsafe("A dynamically accessed callable needs a manual update.");
            }
            "member_expression" if parent.child_by_field_name("object") == Some(node) => {
                if let Some(property) = parent.child_by_field_name("property")
                    && matches!(
                        text(buffer, property.byte_range()).as_str(),
                        "call" | "apply" | "bind"
                    )
                {
                    return Site::Unsafe(
                        "Calls through .call, .apply or .bind need a manual update.",
                    );
                }
                break;
            }
            "call_expression" | "new_expression" if callee(parent) == Some(node) => {
                return read_arguments(parent);
            }
            "parenthesized_expression" | "non_null_expression" | "member_expression" | "string" => {
            }
            "extends_clause" | "class_heritage" => {
                return inherited_constructor(tree, buffer, parent);
            }
            _ => break,
        }
        node = parent;
    }
    Site::Unsafe("The callable is used as a value.")
}

fn inherited_constructor(tree: &TreeSnapshot, buffer: &Buffer, heritage: Node<'_>) -> Site {
    let missing = Site::Unsafe("A subclass inherits this constructor implicitly.");
    let Some(class) = class_at(tree, buffer, heritage.start_byte()) else {
        return missing;
    };
    let Some(constructor) = class.constructor() else {
        return missing;
    };
    let Some(super_call) = &constructor.super_call else {
        return Site::Unsafe("The subclass constructor needs a manual update.");
    };
    let Some(call) = node_at(tree, super_call.start).and_then(|node| {
        std::iter::successors(Some(node), Node::parent)
            .find(|node| node.kind() == "call_expression")
    }) else {
        return Site::Unsafe("The subclass constructor needs a manual update.");
    };
    read_arguments(call)
}

fn read_arguments(node: Node<'_>) -> Site {
    let is_new = node.kind() == "new_expression";
    let arguments = if let Some(list) = node.child_by_field_name("arguments") {
        if list.kind() == "template_string" {
            return Site::Unsafe("A tagged template needs a manual update.");
        }
        if list.kind() != "arguments" || list.has_error() {
            return Site::Unsafe("The call does not have a complete argument list.");
        }
        let mut items = Vec::new();
        let mut effectful_items = Vec::new();
        let mut start = list.start_byte() + 1;
        let mut has_argument = false;
        let mut trailing_comment = None;
        for child in list.children(&mut list.walk()) {
            match child.kind() {
                "spread_element" => {
                    return Site::Unsafe("A spread argument needs a manual update.");
                }
                "," | ")" => {
                    if has_argument {
                        items.push(start..child.start_byte());
                        has_argument = false;
                    } else if child.kind() == ")" && trailing_comment.is_some() {
                        trailing_comment = Some(start..child.start_byte());
                    }
                    if child.kind() == "," {
                        trailing_comment = None;
                    }
                    start = child.end_byte();
                }
                "comment" if !has_argument => trailing_comment = Some(child.byte_range()),
                _ if child.is_named() && !child.is_extra() => {
                    if has_possible_effects(child) {
                        effectful_items.push(items.len());
                    }
                    has_argument = true;
                    trailing_comment = None;
                }
                _ => {}
            }
        }
        Arguments {
            range: list.start_byte() + 1..list.end_byte() - 1,
            items,
            effectful_items,
            parenthesized: true,
            trailing_comment,
        }
    } else if is_new {
        Arguments {
            range: node.end_byte()..node.end_byte(),
            items: Vec::new(),
            effectful_items: Vec::new(),
            parenthesized: false,
            trailing_comment: None,
        }
    } else {
        return Site::Unsafe("The call does not have an argument list.");
    };
    if is_new {
        Site::New { arguments }
    } else {
        Site::Call { arguments }
    }
}

fn has_possible_effects(argument: Node<'_>) -> bool {
    let mut nodes = vec![argument];
    while let Some(node) = nodes.pop() {
        if matches!(
            node.kind(),
            "call_expression"
                | "new_expression"
                | "assignment_expression"
                | "augmented_assignment_expression"
                | "update_expression"
                | "await_expression"
                | "yield_expression"
        ) || (node.kind() == "unary_expression"
            && node
                .child_by_field_name("operator")
                .is_some_and(|operator| operator.kind() == "delete"))
        {
            return true;
        }
        nodes.extend(node.named_children(&mut node.walk()).filter(|child| {
            !scope::function(node)
                || node.child_by_field_name("body") != Some(*child)
                    && node.child_by_field_name("parameters") != Some(*child)
        }));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn parse(path: &str, source: &str) -> (Buffer, TreeSnapshot) {
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path(path).unwrap(), &buffer).unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{source}");
        (buffer, syntax.snapshot())
    }

    #[test]
    fn reads_each_kind_and_the_signature_ranges() {
        for (path, source, needle, kind, name, symbol, parameters, annotation) in [
            (
                "a.ts",
                "function total(tax?: number): number { return tax ?? 0; }",
                "total",
                Kind::Function,
                "total",
                "total",
                "(tax?: number)",
                Some(": number"),
            ),
            (
                "a.tsx",
                "class A { total(qty: number = 1): number { return qty; } }",
                "qty",
                Kind::Method,
                "total",
                "total",
                "(qty: number = 1)",
                Some(": number"),
            ),
            (
                "a.js",
                "const total = qty => qty * 2;",
                "total",
                Kind::Arrow,
                "total",
                "total",
                "qty",
                None,
            ),
            (
                "a.jsx",
                "class Cart { constructor(total = 0) { this.total = total; } }",
                "Cart",
                Kind::Constructor,
                "constructor",
                "Cart",
                "(total = 0)",
                None,
            ),
            (
                "a.js",
                "const a = { total(qty) { return qty; } };",
                "total",
                Kind::Method,
                "total",
                "total",
                "(qty)",
                None,
            ),
        ] {
            let (buffer, tree) = parse(path, source);
            let signature = signature_at(&tree, &buffer, source.find(needle).unwrap()).unwrap();
            assert_eq!(signature.kind, kind);
            assert_eq!(&source[signature.name], name);
            assert_eq!(&source[signature.symbol], symbol);
            assert_eq!(&source[signature.parameters_range], parameters);
            assert_eq!(
                signature.return_type.map(|range| &source[range]),
                annotation
            );
            assert_eq!(signature.parameters.len(), 1);
        }
    }

    #[test]
    fn refuses_overloads_rest_and_destructured_parameters() {
        for (source, needle, refusal) in [
            (
                "export function f(x: string): void; export function f(x: unknown) {}",
                "x: unknown",
                Refusal::Overload,
            ),
            (
                "class A { f(x: string): void; f(x: unknown) {} }",
                "x: unknown",
                Refusal::Overload,
            ),
            ("function f(...xs: number[]) {}", "f(", Refusal::Rest),
            ("function f({x}: {x: number}) {}", "f(", Refusal::Binding),
        ] {
            let (buffer, tree) = parse("a.ts", source);
            assert_eq!(
                signature_at(&tree, &buffer, source.find(needle).unwrap()),
                Err(refusal)
            );
        }
    }

    #[test]
    fn reads_types_defaults_optional_flags_and_jsdoc_tags() {
        let source = r#"/** Quote a price.
 * @param {number} price - Unit price.
 * @param {number} [tax=0] - Tax.
 */
export function total(price: number, tax = 0, label?: string) {}
"#;
        let (buffer, tree) = parse("a.ts", source);
        let signature = signature_at(&tree, &buffer, source.find("total").unwrap()).unwrap();
        assert_eq!(
            &source[signature.parameters[0].annotation.clone().unwrap()],
            "number"
        );
        assert_eq!(
            &source[signature.parameters[1].initializer.clone().unwrap()],
            "0"
        );
        assert!(signature.parameters[2].optional);
        let jsdoc = signature.jsdoc.unwrap();
        assert_eq!(
            jsdoc
                .params
                .iter()
                .map(|param| param.binding.as_str())
                .collect::<Vec<_>>(),
            ["price", "tax"]
        );
        for param in jsdoc.params {
            assert_eq!(&source[param.name], param.binding);
            assert!(source[param.row].contains("@param"));
        }
    }

    #[test]
    fn reads_regular_member_optional_and_new_argument_lists() {
        for (source, expected, constructor) in [
            ("total(1, nested(2, 3));", vec!["1", "nested(2, 3)"], false),
            ("cart.total?.(1, 2);", vec!["1", "2"], false),
            (
                "new total(/* unit price */ 1, 2);",
                vec!["/* unit price */ 1", "2"],
                true,
            ),
            ("new total;", vec![], true),
        ] {
            let (buffer, tree) = parse("a.ts", source);
            let byte = source.find("total").unwrap();
            assert_eq!(invocation_at(&tree, byte), Some(byte));
            let site = call_at(&tree, &buffer, byte..byte + 5);
            let arguments = match site {
                Site::Call { arguments } if !constructor => arguments,
                Site::New { arguments } if constructor => arguments,
                other => panic!("Unexpected {other:?} for {source}"),
            };
            assert_eq!(
                arguments
                    .items
                    .into_iter()
                    .map(|range| source[range].trim())
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn unsafe_call_sites_report_the_reason_and_non_calls_are_ignored() {
        for (source, reason) in [
            ("f(...values);", "spread argument"),
            ("f.call(null, 1);", ".call"),
            ("f.apply(null, [1]);", ".apply"),
            ("f.bind(null);", ".bind"),
            ("const callback = f;", "used as a value"),
            ("f`tagged`;", "tagged template"),
            ("const x = <f />;", "JSX"),
            ("object['f'](1);", "dynamically accessed"),
            (
                "class Child extends f {}",
                "inherits this constructor implicitly",
            ),
            (
                "class Child { f() {} }",
                "overriding or implementing method",
            ),
        ] {
            let (buffer, tree) = parse("a.tsx", source);
            let byte = source.rfind('f').unwrap();
            let site = call_at(&tree, &buffer, byte..byte + 1);
            assert!(
                matches!(site, Site::Unsafe(message) if message.contains(reason)),
                "{source}: {site:?}"
            );
        }
        for source in [
            "import { f } from './a';",
            "export { f } from './a';",
            "type F = typeof f;",
        ] {
            let (buffer, tree) = parse("a.ts", source);
            let byte = source.find(" f").unwrap() + 1;
            let byte = source.rfind(" f").map_or(byte, |last| {
                if source.ends_with(" f;") {
                    last + 1
                } else {
                    byte
                }
            });
            assert_eq!(
                call_at(&tree, &buffer, byte..byte + 1),
                Site::Ignore,
                "{source}"
            );
        }
    }

    #[test]
    fn reads_the_explicit_super_call_through_the_base_reference() {
        let source = "class Child extends Base { constructor() { super(1, 2); } }";
        let (buffer, tree) = parse("a.ts", source);
        let byte = source.find("Base").unwrap();
        let Site::Call { arguments } = call_at(&tree, &buffer, byte..byte + 4) else {
            panic!("the base reference must find the super call");
        };
        assert_eq!(&source[arguments.range], "1, 2");
    }
}
