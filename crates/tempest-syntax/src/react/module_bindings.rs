//! Read the module bindings a selected JSX fragment can re-import.
use std::collections::HashMap;
use std::ops::Range;

use tempest_text::Buffer;
use tempest_text::Change;
use tree_sitter::Node;

use super::{Extraction, TreeSnapshot, contains, text};
use crate::scope::{Binding, type_references, value_references};

#[derive(Clone, Debug)]
pub enum ModuleBinding {
    Private,
    Export { name: String, type_only: bool },
    Import(Import),
}

#[derive(Clone, Debug)]
pub struct Import {
    pub specifier: String,
    pub prefix: String,
    pub suffix: String,
    pub(super) local: Range<usize>,
    pub(super) imported: Option<String>,
    pub(super) type_only: bool,
}

impl Import {
    pub fn exported_name(&self) -> Option<&str> {
        self.imported.as_deref().or_else(|| {
            (self.prefix.ends_with(" from ") && !self.prefix.contains(" * as "))
                .then_some("default")
        })
    }
}

pub fn module_bindings(tree: &TreeSnapshot, buffer: &Buffer) -> HashMap<String, ModuleBinding> {
    let mut bindings = HashMap::new();
    let root = tree.0.root_node();
    for declaration in crate::top_level::scan(tree, buffer).declarations {
        let node = root.named_descendant_for_byte_range(
            declaration.name_range.start,
            declaration.name_range.end,
        );
        let type_only = node.and_then(|node| node.parent()).is_some_and(|parent| {
            matches!(
                parent.kind(),
                "type_alias_declaration" | "interface_declaration"
            )
        });
        let name = declaration.name;
        let exported = if declaration.exported {
            Some(name.clone())
        } else {
            node.and_then(|node| node.parent())
                .and_then(|node| node.parent())
                .filter(|node| node.kind() == "export_statement")
                .filter(|node| {
                    node.children(&mut node.walk())
                        .any(|token| token.kind() == "default")
                })
                .map(|_| "default".into())
        };
        bindings.insert(
            name,
            exported.map_or(ModuleBinding::Private, |name| ModuleBinding::Export {
                name,
                type_only,
            }),
        );
    }
    for statement in root.named_children(&mut root.walk()) {
        let source = statement.child_by_field_name("source");
        match statement.kind() {
            "import_statement" => {
                let Some(clause) = statement
                    .named_children(&mut statement.walk())
                    .find(|node| matches!(node.kind(), "import_clause" | "import_require_clause"))
                else {
                    continue;
                };
                let source = source.or_else(|| clause.child_by_field_name("source"));
                let Some(source) = source else {
                    continue;
                };
                let literal = text(buffer, source);
                if literal.len() < 2 || source.has_error() {
                    continue;
                }
                let specifier = literal[1..literal.len() - 1].to_owned();
                let tail = buffer
                    .slice(source.end_byte()..statement.end_byte())
                    .unwrap()
                    .to_string();
                let suffix = format!("{};", tail.trim_end_matches(';'));
                let type_only = statement
                    .children(&mut statement.walk())
                    .any(|token| token.kind() == "type");
                let keyword = if type_only { "import type" } else { "import" };
                let mut insert = |local: tree_sitter::Node<'_>, imported, prefix, type_only| {
                    bindings.insert(
                        text(buffer, local),
                        ModuleBinding::Import(Import {
                            specifier: specifier.clone(),
                            prefix,
                            suffix: suffix.clone(),
                            local: local.byte_range(),
                            imported,
                            type_only,
                        }),
                    );
                };
                if clause.kind() == "import_require_clause" {
                    if let Some(name) = clause.named_child(0) {
                        let prefix = buffer
                            .slice(statement.start_byte()..source.start_byte())
                            .unwrap()
                            .to_string();
                        insert(name, None, prefix, type_only);
                    }
                    continue;
                }
                for binding in clause.named_children(&mut clause.walk()) {
                    match binding.kind() {
                        "identifier" => {
                            insert(
                                binding,
                                None,
                                format!("{keyword} {} from ", text(buffer, binding)),
                                type_only,
                            );
                        }
                        "namespace_import" => {
                            if let Some(local) = binding.named_child(0) {
                                insert(
                                    local,
                                    None,
                                    format!("{keyword} * as {} from ", text(buffer, local)),
                                    type_only,
                                );
                            }
                        }
                        "named_imports" => {
                            for item in binding.named_children(&mut binding.walk()) {
                                if item.kind() == "import_specifier"
                                    && let Some(name) = item.child_by_field_name("name")
                                {
                                    let local = item.child_by_field_name("alias").unwrap_or(name);
                                    let imported = text(buffer, name);
                                    let imported = match imported.as_bytes() {
                                        [b'\'', .., b'\''] | [b'"', .., b'"'] => {
                                            imported[1..imported.len() - 1].to_owned()
                                        }
                                        _ => imported,
                                    };
                                    insert(
                                        local,
                                        Some(imported),
                                        format!("{keyword} {{ {} }} from ", text(buffer, item)),
                                        type_only
                                            || item
                                                .children(&mut item.walk())
                                                .any(|token| token.kind() == "type"),
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "export_statement" if source.is_none() => {
                if let Some(value) = statement.child_by_field_name("value")
                    && value.kind() == "identifier"
                    && let Some(binding @ ModuleBinding::Private) =
                        bindings.get_mut(&text(buffer, value))
                {
                    *binding = ModuleBinding::Export {
                        name: "default".into(),
                        type_only: false,
                    };
                }
                for clause in statement
                    .named_children(&mut statement.walk())
                    .filter(|node| node.kind() == "export_clause")
                {
                    for item in clause.named_children(&mut clause.walk()) {
                        let Some(local) = item.child_by_field_name("name") else {
                            continue;
                        };
                        let type_only = [statement, item].iter().any(|node| {
                            node.children(&mut node.walk())
                                .any(|token| token.kind() == "type")
                        });
                        let export = item.child_by_field_name("alias").unwrap_or(local);
                        if let Some(binding @ ModuleBinding::Private) =
                            bindings.get_mut(&text(buffer, local))
                        {
                            *binding = ModuleBinding::Export {
                                name: text(buffer, export),
                                type_only,
                            };
                        }
                    }
                }
            }
            _ => {}
        }
    }
    bindings
}

pub(super) fn react_value_import<'a>(
    bindings: &'a HashMap<String, ModuleBinding>,
    reference: &crate::scope::FreeIdentifier,
) -> Option<&'a Import> {
    match bindings.get(&reference.name) {
        Some(ModuleBinding::Import(import))
            if import.specifier == "react"
                && !import.type_only
                && reference.declaration.as_ref() == Some(&import.local) =>
        {
            Some(import)
        }
        _ => None,
    }
}

/// Remove bindings whose only source references leave with the JSX selection.
pub fn moved_import_removals(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    extraction: &Extraction,
    keep_bindings: &[&str],
) -> Vec<Change> {
    use std::collections::HashSet;

    let root = tree.0.root_node();
    let mut moved = HashSet::new();
    let mut kept = HashSet::new();
    let leaves_source = |range: &Range<usize>| {
        contains(&extraction.selection.range, range)
            && extraction
                .selection
                .key
                .as_ref()
                .is_none_or(|key| !contains(key, range))
    };
    for reference in value_references(tree, buffer, root.byte_range(), true)
        .into_iter()
        .chain(type_references(tree, buffer, root.byte_range(), true))
    {
        if reference.binding != Binding::Import {
            continue;
        }
        if let Some(declaration) = reference.declaration {
            if leaves_source(&reference.range) {
                moved.insert(declaration);
            } else {
                kept.insert(declaration);
            }
        }
    }
    if moved.is_empty() {
        return Vec::new();
    }
    // JSDoc can contain a type use even when the grammar stores it as a comment.
    let jsdoc_names = super::conversion::descendants(root)
        .filter(|node| node.kind() == "comment" && !leaves_source(&node.byte_range()))
        .map(|node| text(buffer, node))
        .filter(|comment| comment.starts_with("/**"))
        .flat_map(|comment| {
            comment
                .split(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '$')))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect::<HashSet<_>>();
    let removals = |local: Node<'_>| {
        let range = local.byte_range();
        moved.contains(&range) && !kept.contains(&range) && {
            let name = text(buffer, local);
            !keep_bindings.contains(&name.as_str())
                && !jsdoc_names.contains(&name)
                && crate::top_level::local_export(tree, buffer, &name).is_none()
        }
    };
    let mut changes = Vec::new();
    for statement in root
        .named_children(&mut root.walk())
        .filter(|node| node.kind() == "import_statement")
    {
        let Some(clause) = statement
            .named_children(&mut statement.walk())
            .find(|node| matches!(node.kind(), "import_clause" | "import_require_clause"))
        else {
            continue;
        };
        if clause.kind() == "import_require_clause" {
            if clause.named_child(0).is_some_and(removals) {
                changes.push(Change::new(statement.byte_range(), ""));
            }
            continue;
        }

        let mut parts = Vec::new();
        let mut inner_edits = Vec::new();
        for part in clause
            .named_children(&mut clause.walk())
            .filter(|node| !node.is_extra())
        {
            let remove = match part.kind() {
                "identifier" => removals(part),
                "namespace_import" => part.named_child(0).is_some_and(removals),
                "named_imports" => {
                    let names = part
                        .named_children(&mut part.walk())
                        .filter(|node| node.kind() == "import_specifier")
                        .map(|item| {
                            let name = item
                                .child_by_field_name("alias")
                                .or_else(|| item.child_by_field_name("name"));
                            (item, name.is_some_and(removals))
                        })
                        .collect::<Vec<_>>();
                    if !names.is_empty() && names.iter().all(|(_, remove)| *remove) {
                        true
                    } else {
                        remove_import_items(&names, &mut inner_edits);
                        false
                    }
                }
                _ => false,
            };
            parts.push((part, remove));
        }
        if !parts.is_empty() && parts.iter().all(|(_, remove)| *remove) {
            changes.push(Change::new(statement.byte_range(), ""));
        } else {
            remove_import_items(&parts, &mut changes);
            changes.extend(inner_edits);
        }
    }
    changes
}

fn remove_import_items(items: &[(Node<'_>, bool)], changes: &mut Vec<Change>) {
    let last_kept = items.iter().rposition(|(_, remove)| !remove);
    for (index, (item, remove)) in items.iter().enumerate() {
        if *remove {
            changes.push(Change::new(item.byte_range(), ""));
        }
        if (*remove || (Some(index) == last_kept && index + 1 < items.len()))
            && let Some(comma) = std::iter::successors(item.next_sibling(), Node::next_sibling)
                .find(|sibling| !sibling.is_extra())
                .filter(|sibling| sibling.kind() == ",")
        {
            changes.push(Change::new(comma.byte_range(), ""));
        }
    }
}
