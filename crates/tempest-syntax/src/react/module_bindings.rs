//! Read the module bindings a selected JSX fragment can re-import.
use std::collections::HashMap;

use tempest_text::Buffer;

use super::{TreeSnapshot, text};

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
                let mut insert = |local, prefix| {
                    bindings.insert(
                        local,
                        ModuleBinding::Import(Import {
                            specifier: specifier.clone(),
                            prefix,
                            suffix: suffix.clone(),
                        }),
                    );
                };
                if clause.kind() == "import_require_clause" {
                    if let Some(name) = clause.named_child(0) {
                        let prefix = buffer
                            .slice(statement.start_byte()..source.start_byte())
                            .unwrap()
                            .to_string();
                        insert(text(buffer, name), prefix);
                    }
                    continue;
                }
                for binding in clause.named_children(&mut clause.walk()) {
                    match binding.kind() {
                        "identifier" => {
                            let local = text(buffer, binding);
                            insert(local.clone(), format!("{keyword} {local} from "));
                        }
                        "namespace_import" => {
                            if let Some(local) = binding.named_child(0) {
                                let local = text(buffer, local);
                                insert(local.clone(), format!("{keyword} * as {local} from "));
                            }
                        }
                        "named_imports" => {
                            for item in binding.named_children(&mut binding.walk()) {
                                if item.kind() == "import_specifier"
                                    && let Some(local) = item
                                        .child_by_field_name("alias")
                                        .or_else(|| item.child_by_field_name("name"))
                                {
                                    insert(
                                        text(buffer, local),
                                        format!("{keyword} {{ {} }} from ", text(buffer, item)),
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
