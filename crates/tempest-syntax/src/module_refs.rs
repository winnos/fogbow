//! Literal JS/TS module specifiers with source ranges.
use std::{collections::HashMap, ops::Range};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::TreeSnapshot;

pub fn specifiers(tree: &TreeSnapshot, buffer: &Buffer) -> Vec<(Range<usize>, String)> {
    let root = tree.0.root_node();
    let mut cursor = root.walk();
    let mut result = Vec::new();
    loop {
        let node = cursor.node();
        let source = match node.kind() {
            "import_statement" | "export_statement" | "import_require_clause" => {
                node.child_by_field_name("source")
            }
            "call_expression" if is_module_call(node, buffer) => {
                node.child_by_field_name("arguments").and_then(|args| {
                    args.named_children(&mut args.walk())
                        .find(|arg| !arg.is_extra())
                })
            }
            _ => None,
        };
        if let Some(source) = source
            && let Some(value) = literal(source, buffer)
        {
            result.push((source.byte_range(), value));
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return result;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

fn is_module_call(node: Node<'_>, buffer: &Buffer) -> bool {
    node.child_by_field_name("function")
        .is_some_and(|function| {
            function.kind() == "import"
                || (function.kind() == "identifier"
                    && buffer
                        .slice(function.byte_range())
                        .is_ok_and(|name| name.to_string() == "require"))
        })
}

fn literal(node: Node<'_>, buffer: &Buffer) -> Option<String> {
    if !matches!(node.kind(), "string" | "template_string")
        || node
            .named_children(&mut node.walk())
            .any(|child| child.kind() == "template_substitution")
    {
        return None;
    }
    let range = node.start_byte() + 1..node.end_byte().checked_sub(1)?;
    let text = buffer.slice(range).ok()?.to_string();
    Some(text)
}

/// The content range of a module string at the caret.
pub fn specifier_at(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> Option<Range<usize>> {
    let mut node = tree.0.root_node().descendant_for_byte_range(byte, byte)?;
    loop {
        if matches!(node.kind(), "string" | "template_string") {
            let start = node.start_byte() + 1;
            let end = node.end_byte().checked_sub(1)?;
            let parent = node.parent()?;
            let module = match parent.kind() {
                "import_statement" | "export_statement" | "import_require_clause" => {
                    parent.child_by_field_name("source") == Some(node)
                }
                "arguments" => parent.parent().is_some_and(|call| {
                    is_module_call(call, buffer)
                        && parent
                            .named_children(&mut parent.walk())
                            .find(|arg| !arg.is_extra())
                            == Some(node)
                }),
                _ => false,
            };
            return (module && (start..=end).contains(&byte) && literal(node, buffer).is_some())
                .then_some(start..end);
        }
        node = node.parent()?;
    }
}

/// Find the original name of a named import at its declaration or at a bound use.
pub fn named_import_at(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Option<(String, String)> {
    use crate::scope::{Binding, free_identifiers, free_type_identifiers};

    let root = tree.0.root_node();
    let node = root.descendant_for_byte_range(byte, byte)?;
    if !matches!(
        node.kind(),
        "identifier" | "type_identifier" | "shorthand_property_identifier"
    ) {
        return None;
    }
    let specifier = if let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == "import_specifier")
    {
        parent
    } else {
        let range = node.byte_range();
        let binding = free_identifiers(tree, buffer, range.clone())
            .into_iter()
            .chain(free_type_identifiers(tree, buffer, range))
            .find(|item| item.binding == Binding::Import)?;
        let range = binding.declaration?;
        root.descendant_for_byte_range(range.start, range.end)?
            .parent()
            .filter(|parent| parent.kind() == "import_specifier")?
    };
    let name = specifier.child_by_field_name("name")?;
    let name = literal(name, buffer)
        .or_else(|| Some(buffer.slice(name.byte_range()).ok()?.to_string()))?;
    if name == "default" {
        return None;
    }
    let statement = specifier.parent()?.parent()?.parent()?;
    let module = literal(statement.child_by_field_name("source")?, buffer)?;
    Some((name, module))
}

/// Locate a named export without following a module's re-export chain.
pub fn named_export_at(tree: &TreeSnapshot, buffer: &Buffer, name: &str) -> Option<usize> {
    let module = crate::top_level::scan(tree, buffer);
    if let Some(declaration) = module.declarations.iter().find(|declaration| {
        declaration.exported && declaration.name == name
            || crate::top_level::local_export(tree, buffer, &declaration.name)
                .is_some_and(|(exported, _)| exported == name)
    }) {
        return Some(declaration.name_range.start);
    }
    let root = tree.0.root_node();
    for statement in root
        .named_children(&mut root.walk())
        .filter(|node| node.kind() == "export_statement")
    {
        for clause in statement
            .named_children(&mut statement.walk())
            .filter(|node| node.kind() == "export_clause")
        {
            for item in clause.named_children(&mut clause.walk()) {
                let Some(exported) = item
                    .child_by_field_name("alias")
                    .or_else(|| item.child_by_field_name("name"))
                else {
                    continue;
                };
                if literal(exported, buffer).is_some_and(|text| text == name)
                    || buffer
                        .slice(exported.byte_range())
                        .is_ok_and(|text| text.to_string() == name)
                {
                    return Some(exported.start_byte());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    #[test]
    fn finds_static_imports_reexports_require_and_dynamic_import() {
        let source = "import type { A } from './a';\nimport './init';\nexport { B } from './b';\nexport * from './c';\nconst d = require('./d');\nvoid import('./e');\nimport F = require('./f');\nconst ignored = './string';\nobj.require('./method');";
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path("main.ts").unwrap(), &buffer).unwrap();
        let specifiers = specifiers(&syntax.snapshot(), &buffer);
        assert_eq!(
            specifiers
                .iter()
                .map(|(_, specifier)| specifier.as_str())
                .collect::<Vec<_>>(),
            ["./a", "./init", "./b", "./c", "./d", "./e", "./f"]
        );
        for (range, specifier) in specifiers {
            assert_eq!(&source[range], format!("'{specifier}'"));
        }
    }
}

/// Find static import and re-export sites, including uses bound to a local import.
pub fn named_import_sites(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    exported: &str,
) -> Vec<(String, Vec<Range<usize>>)> {
    use crate::scope::{Binding, type_references, value_references};

    let root = tree.0.root_node();
    let mut sites = Vec::new();
    let mut bindings = HashMap::new();
    for statement in root.named_children(&mut root.walk()) {
        if !matches!(statement.kind(), "import_statement" | "export_statement") {
            continue;
        }
        let Some(specifier) = statement
            .child_by_field_name("source")
            .and_then(|source| literal(source, buffer))
        else {
            continue;
        };
        let Some(clause) = statement
            .named_children(&mut statement.walk())
            .find_map(|node| match node.kind() {
                "export_clause" => Some(node),
                "import_clause" => node
                    .named_children(&mut node.walk())
                    .find(|child| child.kind() == "named_imports"),
                _ => None,
            })
        else {
            continue;
        };
        for item in clause.named_children(&mut clause.walk()) {
            if let Some(name) = item.child_by_field_name("name")
                && buffer
                    .slice(name.byte_range())
                    .is_ok_and(|text| text.to_string() == exported)
            {
                if item.kind() == "import_specifier" {
                    let local = item.child_by_field_name("alias").unwrap_or(name);
                    bindings.insert(local.byte_range(), sites.len());
                }
                sites.push((specifier.clone(), vec![name.byte_range()]));
            }
        }
    }
    if !bindings.is_empty() {
        let range = root.byte_range();
        for reference in value_references(tree, buffer, range.clone(), true)
            .into_iter()
            .chain(type_references(tree, buffer, range, true))
        {
            if reference.binding == Binding::Import
                && let Some(index) = reference.declaration.and_then(|range| bindings.get(&range))
            {
                sites[*index].1.push(reference.range);
            }
        }
    }
    sites
}
