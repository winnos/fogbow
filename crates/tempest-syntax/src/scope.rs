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
}

struct Declaration<'tree> {
    name: Node<'tree>,
    scope: Node<'tree>,
    binding: Binding,
}

pub fn free_identifiers<'tree>(
    tree: &'tree TreeSnapshot,
    buffer: &Buffer,
    range: Range<usize>,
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
            && matches!(node.kind(), "identifier" | "shorthand_property_identifier")
            && is_reference(node)
            && let Ok(name) = buffer.slice(node.byte_range())
        {
            references.push((name.to_string(), node));
        }
        let mut record = |name: Node<'tree>, scope: Node<'tree>, binding| {
            if let Ok(text) = buffer.slice(name.byte_range()) {
                declarations
                    .entry(text.to_string())
                    .or_default()
                    .push(Declaration {
                        name,
                        scope,
                        binding,
                    });
            }
        };
        declare(node, &mut record);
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
            let binding =
                std::iter::successors(reference.parent(), Node::parent).find_map(|scope| {
                    definitions
                        .iter()
                        .find(|declaration| declaration.scope == scope)
                });
            if binding.is_some_and(|declaration| contains(&range, declaration.name)) {
                return None;
            }
            Some(FreeIdentifier {
                name,
                range: reference.byte_range(),
                binding: binding.map_or(Binding::Global, |declaration| declaration.binding),
            })
        })
        .collect()
}

fn contains(range: &Range<usize>, node: Node<'_>) -> bool {
    range.start <= node.start_byte() && node.end_byte() <= range.end
}

fn is_reference(node: Node<'_>) -> bool {
    !std::iter::successors(node.parent(), Node::parent).any(|parent| {
        matches!(
            parent.kind(),
            "import_statement" | "import_alias" | "export_specifier" | "type_annotation"
        )
    })
}

fn function(node: Node<'_>) -> bool {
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
}
