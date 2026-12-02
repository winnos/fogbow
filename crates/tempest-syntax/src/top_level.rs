//! Scan module-level JavaScript and TypeScript bindings.
use crate::TreeSnapshot;
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    pub name: String,
    pub name_range: Range<usize>,
    pub range: Range<usize>,
    pub exported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportBinding {
    pub name: String,
    pub module: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSpecifier {
    pub name: String,
    pub module: Option<String>,
}

#[derive(Default)]
pub struct Module {
    pub declarations: Vec<Declaration>,
    pub imports: Vec<ImportBinding>,
    pub exports: Vec<ExportSpecifier>,
    pub wildcard_exports: Vec<String>,
    pub default_exports: Vec<Range<usize>>,
}

pub fn scan(tree: &TreeSnapshot, buffer: &Buffer) -> Module {
    let mut module = Module::default();
    let root = tree.0.root_node();
    for statement in root.named_children(&mut root.walk()) {
        let range = statement.byte_range();
        match statement.kind() {
            "import_statement" => imports(statement, buffer, &mut module.imports),
            "import_alias" => {
                let mut cursor = statement.walk();
                let mut children = statement
                    .named_children(&mut cursor)
                    .filter(|child| !child.is_extra());
                if let (Some(name), Some(alias)) = (children.next(), children.next()) {
                    module.imports.push(ImportBinding {
                        name: text(buffer, name),
                        module: text(buffer, alias),
                    });
                }
            }
            "export_statement" => {
                let default_export = exports(statement, buffer, &mut module.exports)
                    || statement
                        .children(&mut statement.walk())
                        .any(|node| node.kind() == "default");
                if default_export {
                    module.default_exports.push(range.clone());
                }
                if statement
                    .children(&mut statement.walk())
                    .any(|node| node.kind() == "*")
                    && let Some(source) = statement.child_by_field_name("source")
                {
                    module.wildcard_exports.push(property_text(buffer, source));
                }
                if let Some(declaration) = statement.child_by_field_name("declaration") {
                    let start = module.declarations.len();
                    bindings(declaration, buffer, &range, &mut module.declarations);
                    for declaration in &mut module.declarations[start..] {
                        declaration.exported = !default_export;
                    }
                }
            }
            _ => bindings(statement, buffer, &range, &mut module.declarations),
        }
    }
    module
}

/// Module specifiers of static imports, including side-effect-only imports.
pub fn static_imports(tree: &TreeSnapshot, buffer: &Buffer) -> Vec<String> {
    let root = tree.0.root_node();
    root.named_children(&mut root.walk())
        .filter(|statement| statement.kind() == "import_statement")
        .filter_map(|statement| {
            let source = statement.child_by_field_name("source").or_else(|| {
                statement
                    .named_children(&mut statement.walk())
                    .find(|child| child.kind() == "import_require_clause")?
                    .child_by_field_name("source")
            })?;
            Some(property_text(buffer, source))
        })
        .collect()
}

/// Whether this file has explicit module syntax.
pub fn is_module(tree: &TreeSnapshot) -> bool {
    let root = tree.0.root_node();
    root.named_children(&mut root.walk())
        .any(|node| matches!(node.kind(), "import_statement" | "export_statement"))
}

/// The insertion point after the module's directives and initial imports.
pub fn import_insertion(tree: &TreeSnapshot, buffer: &Buffer) -> usize {
    let root = tree.0.root_node();
    let mut end = 0;
    for node in root.named_children(&mut root.walk()) {
        if node.kind() == "comment" {
            let comment = text(buffer, node);
            if comment.starts_with("///")
                || comment
                    .trim_start_matches('/')
                    .trim_start()
                    .starts_with("@ts-")
                || (end > 0 && buffer.byte_to_line(end) == buffer.byte_to_line(node.start_byte()))
            {
                end = node.end_byte();
            }
            continue;
        }
        let header = matches!(
            node.kind(),
            "hash_bang_line" | "import_statement" | "import_alias"
        ) || (node.kind() == "expression_statement"
            && node
                .named_child(0)
                .is_some_and(|value| value.kind() == "string"));
        if !header {
            break;
        }
        end = node.end_byte();
    }
    end
}

/// The exported spelling of a local binding explicitly re-exported by its file.
pub fn local_export(tree: &TreeSnapshot, buffer: &Buffer, local: &str) -> Option<(String, bool)> {
    let root = tree.0.root_node();
    for node in root.named_children(&mut root.walk()) {
        if node.kind() != "export_statement" || node.child_by_field_name("source").is_some() {
            continue;
        }
        if node
            .child_by_field_name("value")
            .is_some_and(|value| value.kind() == "identifier" && text(buffer, value) == local)
        {
            return Some(("default".into(), false));
        }
        for list in node
            .named_children(&mut node.walk())
            .filter(|list| list.kind() == "export_clause")
        {
            for item in list.named_children(&mut list.walk()) {
                if item
                    .child_by_field_name("name")
                    .is_some_and(|name| text(buffer, name) == local)
                {
                    let exported = property_text(buffer, specifier_name(item)?);
                    let type_only = [node, item].into_iter().any(|part| {
                        part.children(&mut part.walk())
                            .any(|child| child.kind() == "type")
                    });
                    return Some((exported, type_only));
                }
            }
        }
    }
    None
}

/// Whether the selected statements contain JSX, including when the request is at a caret.
pub fn contains_jsx(tree: &TreeSnapshot, range: Range<usize>) -> bool {
    let root = tree.0.root_node();
    root.named_children(&mut root.walk())
        .filter(|statement| touches(&statement.byte_range(), &range))
        .any(has_jsx)
}

/// Whether a selection overlaps a statement, or a caret is inside it.
pub fn touches(statement: &Range<usize>, range: &Range<usize>) -> bool {
    if range.is_empty() {
        statement.contains(&range.start)
    } else {
        statement.start < range.end && range.start < statement.end
    }
}

/// Whether a selection avoids cutting through any top-level statement.
pub fn covers_statements(tree: &TreeSnapshot, range: &Range<usize>) -> bool {
    let root = tree.0.root_node();
    root.named_children(&mut root.walk())
        .filter(|statement| !statement.is_extra())
        .map(|statement| statement.byte_range())
        .filter(|statement| touches(statement, range))
        .all(|statement| range.start <= statement.start && statement.end <= range.end)
}

fn has_jsx(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    loop {
        if matches!(
            cursor.node().kind(),
            "jsx_element" | "jsx_self_closing_element"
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

fn bindings(node: Node<'_>, buffer: &Buffer, range: &Range<usize>, output: &mut Vec<Declaration>) {
    match node.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "function_signature"
        | "class_declaration"
        | "abstract_class_declaration"
        | "type_alias_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "variable_declarator" => {
            if let Some(name) = node.child_by_field_name("name") {
                bindings(name, buffer, range, output);
            }
        }
        "ambient_declaration"
        | "lexical_declaration"
        | "variable_declaration"
        | "array_pattern"
        | "object_pattern"
        | "rest_pattern" => {
            for child in node.named_children(&mut node.walk()) {
                bindings(child, buffer, range, output);
            }
        }
        // The TypeScript grammar also admits a namespace as an expression statement.
        "expression_statement" => {
            for child in node.named_children(&mut node.walk()) {
                if child.kind() == "internal_module" {
                    bindings(child, buffer, range, output);
                }
            }
        }
        "internal_module" | "module" => {
            let Some(mut name) = node.child_by_field_name("name") else {
                return;
            };
            while let Some(object) = name.child_by_field_name("object") {
                name = object;
            }
            bindings(name, buffer, range, output);
        }
        "pair_pattern" | "assignment_pattern" | "object_assignment_pattern" => {
            let field = if node.kind() == "pair_pattern" {
                "value"
            } else {
                "left"
            };
            if let Some(binding) = node.child_by_field_name(field) {
                bindings(binding, buffer, range, output);
            }
        }
        "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
            output.push(Declaration {
                name: text(buffer, node),
                name_range: node.byte_range(),
                range: range.clone(),
                exported: false,
            });
        }
        _ => {}
    }
}

fn imports(node: Node<'_>, buffer: &Buffer, output: &mut Vec<ImportBinding>) {
    let clause = node
        .named_children(&mut node.walk())
        .find(|child| matches!(child.kind(), "import_clause" | "import_require_clause"));
    let Some(clause) = clause else { return };
    let Some(source) = node
        .child_by_field_name("source")
        .or_else(|| clause.child_by_field_name("source"))
    else {
        return;
    };
    let module = property_text(buffer, source);
    let mut push = |name| {
        output.push(ImportBinding {
            name: text(buffer, name),
            module: module.clone(),
        })
    };
    for binding in clause.named_children(&mut clause.walk()) {
        match binding.kind() {
            "identifier" => push(binding),
            "namespace_import" => {
                if let Some(name) = binding
                    .named_children(&mut binding.walk())
                    .find(|child| child.kind() == "identifier")
                {
                    push(name);
                }
            }
            "named_imports" => {
                for specifier in binding.named_children(&mut binding.walk()) {
                    if let Some(name) = specifier_name(specifier) {
                        push(name);
                    }
                }
            }
            _ => {}
        }
    }
}

fn exports(node: Node<'_>, buffer: &Buffer, output: &mut Vec<ExportSpecifier>) -> bool {
    let module = node
        .child_by_field_name("source")
        .map(|source| property_text(buffer, source));
    let mut has_default = false;
    let mut push = |node| {
        let name = property_text(buffer, node);
        has_default |= name == "default";
        output.push(ExportSpecifier {
            name,
            module: module.clone(),
        });
    };
    for clause in node.named_children(&mut node.walk()) {
        match clause.kind() {
            "export_clause" => {
                for specifier in clause.named_children(&mut clause.walk()) {
                    if let Some(name) = specifier_name(specifier) {
                        push(name);
                    }
                }
            }
            "namespace_export" => {
                if let Some(name) = clause
                    .named_children(&mut clause.walk())
                    .find(|child| !child.is_extra())
                {
                    push(name);
                }
            }
            _ => {}
        }
    }
    has_default
}

fn specifier_name(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("alias")
        .or_else(|| node.child_by_field_name("name"))
}

fn text(buffer: &Buffer, node: Node<'_>) -> String {
    buffer
        .slice(node.byte_range())
        .map(|text| text.to_string())
        .unwrap_or_default()
}

fn property_text(buffer: &Buffer, node: Node<'_>) -> String {
    let value = text(buffer, node);
    if node.kind() == "string" && value.len() >= 2 {
        value[1..value.len() - 1].to_owned()
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn parse(path: &str, source: &str) -> Module {
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path(path).unwrap(), &buffer).unwrap();
        scan(&tree.snapshot(), &buffer)
    }

    fn names(module: &Module) -> Vec<&str> {
        module
            .declarations
            .iter()
            .map(|item| item.name.as_str())
            .collect()
    }

    #[test]
    fn functions_classes_variables_types_interfaces_enums_and_namespaces_are_listed() {
        let module = parse(
            "a.ts",
            "
            function f() {} function* g() {}
            class C {} abstract class A {}
            var v = 1; let l = 2; const c = 3, d = 4;
            type T = number; interface I {} enum E {} namespace N.Inner {}
        ",
        );
        assert_eq!(
            names(&module),
            ["f", "g", "C", "A", "v", "l", "c", "d", "T", "I", "E", "N"]
        );
    }

    #[test]
    fn exported_default_and_declared_forms_are_listed_with_the_whole_statement_range() {
        let source = "export default function main() {}\nexport declare const count: number;\ndeclare function boot(): void;";
        let module = parse("a.ts", source);
        assert_eq!(names(&module), ["main", "count", "boot"]);
        assert_eq!(
            module
                .declarations
                .iter()
                .map(|item| &source[item.range.clone()])
                .collect::<Vec<_>>(),
            source.lines().collect::<Vec<_>>()
        );
        assert_eq!(
            module.default_exports,
            [module.declarations[0].range.clone()]
        );
        assert_eq!(
            parse("a.ts", "export default class {}")
                .default_exports
                .len(),
            1
        );
    }

    #[test]
    fn destructuring_declarators_list_every_bound_name() {
        let source = "const { key: renamed, [expr]: [first = get(), ...rest], shorthand = init(), ...tail } = obj, last = value;";
        let module = parse("a.ts", source);
        assert_eq!(
            names(&module),
            ["renamed", "first", "rest", "shorthand", "tail", "last"]
        );
        assert!(
            module
                .declarations
                .iter()
                .all(|item| item.range == (0..source.len()))
        );
    }

    #[test]
    fn imports_reexports_and_nested_declarations_are_ignored() {
        let module = parse(
            "a.ts",
            "
            import { a } from './a'; export { b } from './b'; export * from './c';
            if (ready) { const nested = 1; } const expression = function inner() {};
            function outer() { class Inner {} }
        ",
        );
        assert_eq!(names(&module), ["expression", "outer"]);
        assert!(module.default_exports.is_empty());
    }

    #[test]
    fn javascript_and_tsx_sources_are_scanned() {
        assert_eq!(
            names(&parse(
                "a.js",
                "export function* get() {}; const { item } = obj"
            )),
            ["get", "item"]
        );
        assert_eq!(
            names(&parse("a.tsx", "export const View = () => <><Item /></>;")),
            ["View"]
        );
    }

    #[test]
    fn jsx_is_detected_only_in_the_statements_touched_by_the_move() {
        let source = "export const count = 1;\nexport function View() { return <><Item /></>; }";
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path("a.tsx").unwrap(), &buffer)
            .unwrap()
            .snapshot();
        let caret = source.find("View").unwrap();
        assert!(!contains_jsx(&tree, 0..source.find('\n').unwrap()));
        assert!(contains_jsx(&tree, caret..caret));
        assert!(contains_jsx(&tree, 0..source.len()));
    }

    #[test]
    fn imports_and_export_specifiers_are_reported_with_their_module() {
        let module = parse(
            "a.ts",
            "
            import primary, { member as local, original } from './items';
            import * as all from 'package';
            import legacy = require('./legacy');
            import './side-effects';
            export { local as publicName }; export { original as exported } from './items';
            export * as group from './group'; export { original as default } from './items';
        ",
        );
        let imports: Vec<_> = module
            .imports
            .iter()
            .map(|item| (item.name.as_str(), item.module.as_str()))
            .collect();
        assert_eq!(
            imports,
            [
                ("primary", "./items"),
                ("local", "./items"),
                ("original", "./items"),
                ("all", "package"),
                ("legacy", "./legacy")
            ]
        );
        let exports: Vec<_> = module
            .exports
            .iter()
            .map(|item| (item.name.as_str(), item.module.as_deref()))
            .collect();
        assert_eq!(
            exports,
            [
                ("publicName", None),
                ("exported", Some("./items")),
                ("group", Some("./group")),
                ("default", Some("./items"))
            ]
        );
        assert_eq!(module.default_exports.len(), 1);
    }
}
