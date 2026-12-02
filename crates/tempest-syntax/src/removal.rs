//! Declaration ranges for Safe Delete.
use std::{fmt, ops::Range};

use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{TreeSnapshot, declaration::preceding_jsdoc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    pub name: Range<usize>,
    pub declaration: Range<usize>,
    pub exports: Vec<Range<usize>>,
    pub exported: bool,
    pub parameter: bool,
    module_marker: Option<(Range<usize>, &'static str)>,
}

impl Removal {
    pub fn replacement(&self, range: &Range<usize>) -> &'static str {
        self.module_marker
            .as_ref()
            .filter(|(marker, _)| marker == range)
            .map_or("", |(_, text)| *text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoDeclaration,
    Binding,
    Overload,
    EnumMember,
    Namespace,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDeclaration => "Place the caret on a supported declaration name.",
            Self::Binding => "Safe Delete requires a single named binding.",
            Self::Overload => "Safe Delete cannot remove overloaded declarations.",
            Self::EnumMember => "Safe Delete cannot remove an enum member.",
            Self::Namespace => "Safe Delete cannot remove a namespace.",
        })
    }
}

pub fn removable_at(tree: &TreeSnapshot, buffer: &Buffer, byte: usize) -> Result<Removal, Refusal> {
    let root = tree.0.root_node();
    let byte = byte.min(buffer.len_bytes());
    let node = root
        .named_descendant_for_byte_range(byte, byte)
        .ok_or(Refusal::NoDeclaration)?;
    for owner in std::iter::successors(Some(node), Node::parent) {
        let default_parameter = owner.kind() == "assignment_pattern"
            && owner
                .parent()
                .is_some_and(|parent| parent.kind() == "formal_parameters");
        let name = owner
            .child_by_field_name("name")
            .or_else(|| owner.child_by_field_name("pattern"))
            .or_else(|| {
                default_parameter
                    .then(|| owner.child_by_field_name("left"))
                    .flatten()
            });
        let Some(name) = name.filter(|name| on(*name, byte)) else {
            continue;
        };
        let mut parameter = false;
        let declaration = match owner.kind() {
            "function_declaration" | "generator_function_declaration" => {
                check_overload(owner, name, buffer)?;
                wrapper(owner)
            }
            "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => wrapper(owner),
            "variable_declarator" => {
                let parent = owner.parent().ok_or(Refusal::NoDeclaration)?;
                if parent
                    .named_children(&mut parent.walk())
                    .filter(|node| node.kind() == "variable_declarator")
                    .count()
                    != 1
                {
                    return Err(Refusal::Binding);
                }
                if !matches!(
                    parent.kind(),
                    "lexical_declaration" | "variable_declaration"
                ) || !is_statement(parent)
                {
                    return Err(Refusal::NoDeclaration);
                }
                wrapper(parent)
            }
            "method_definition" | "field_definition" | "public_field_definition" => {
                if !owner
                    .parent()
                    .is_some_and(|body| body.kind() == "class_body")
                {
                    return Err(Refusal::NoDeclaration);
                }
                check_overload(owner, name, buffer)?;
                owner
            }
            "function_signature" | "method_signature" | "abstract_method_signature" => {
                return Err(Refusal::Overload);
            }
            "enum_assignment" | "enum_body" => return Err(Refusal::EnumMember),
            "internal_module" | "module" => return Err(Refusal::Namespace),
            "required_parameter" | "optional_parameter" => {
                parameter = true;
                owner
            }
            _ if default_parameter => {
                parameter = true;
                owner
            }
            _ => continue,
        };
        if !matches!(
            name.kind(),
            "identifier"
                | "type_identifier"
                | "property_identifier"
                | "private_property_identifier"
        ) {
            return Err(Refusal::Binding);
        }
        return Ok(build(root, declaration, name, parameter, buffer));
    }
    if matches!(node.kind(), "identifier" | "property_identifier") {
        if node
            .parent()
            .is_some_and(|parent| parent.kind() == "enum_body")
        {
            return Err(Refusal::EnumMember);
        }
        if node
            .parent()
            .is_some_and(|parent| parent.kind() == "formal_parameters")
            || node.parent().is_some_and(|parent| {
                parent.kind() == "arrow_function"
                    && parent.child_by_field_name("parameter") == Some(node)
            })
        {
            return Ok(build(root, node, node, true, buffer));
        }
    }
    Err(Refusal::NoDeclaration)
}

fn on(node: Node<'_>, byte: usize) -> bool {
    node.start_byte() <= byte && byte <= node.end_byte()
}

fn is_statement(node: Node<'_>) -> bool {
    node.parent().is_some_and(|parent| {
        matches!(
            parent.kind(),
            "program"
                | "statement_block"
                | "export_statement"
                | "ambient_declaration"
                | "switch_case"
                | "switch_default"
        )
    })
}

fn wrapper(mut node: Node<'_>) -> Node<'_> {
    while let Some(parent) = node
        .parent()
        .filter(|parent| matches!(parent.kind(), "export_statement" | "ambient_declaration"))
    {
        node = parent;
    }
    node
}

fn check_overload(node: Node<'_>, name: Node<'_>, buffer: &Buffer) -> Result<(), Refusal> {
    let some_wrapper = wrapper(node);
    let Some(parent) = some_wrapper.parent() else {
        return Ok(());
    };
    let name = text(buffer, name);
    if parent.named_children(&mut parent.walk()).any(|sibling| {
        let sibling = sibling
            .child_by_field_name("declaration")
            .unwrap_or(sibling);
        matches!(
            sibling.kind(),
            "function_signature" | "method_signature" | "abstract_method_signature"
        ) && sibling
            .child_by_field_name("name")
            .is_some_and(|candidate| text(buffer, candidate) == name)
    }) {
        return Err(Refusal::Overload);
    }
    Ok(())
}

fn build(
    root: Node<'_>,
    declaration: Node<'_>,
    name: Node<'_>,
    parameter: bool,
    buffer: &Buffer,
) -> Removal {
    let exports = if declaration.parent() == Some(root) {
        export_ranges(root, &text(buffer, name), buffer)
    } else {
        Vec::new()
    };
    let exported = declaration.parent() == Some(root)
        && (declaration.kind() == "export_statement" || !exports.is_empty());
    let declaration = if parameter {
        declaration.byte_range()
    } else {
        let start = preceding_jsdoc(declaration, buffer)
            .unwrap_or(declaration)
            .start_byte();
        let end = declaration
            .next_sibling()
            .filter(|node| node.kind() == ";")
            .map_or(declaration.end_byte(), |semi| semi.end_byte());
        whole_line(start..end, buffer)
    };
    let module_marker = exported
        .then(|| preserve_module(root, &declaration, &exports, buffer))
        .flatten();
    Removal {
        name: name.byte_range(),
        declaration,
        exports,
        exported,
        parameter,
        module_marker,
    }
}

fn preserve_module(
    root: Node<'_>,
    declaration: &Range<usize>,
    exports: &[Range<usize>],
    buffer: &Buffer,
) -> Option<(Range<usize>, &'static str)> {
    let mut marker = None;
    for statement in root.named_children(&mut root.walk()) {
        if !matches!(statement.kind(), "import_statement" | "export_statement") {
            continue;
        }
        let range = std::iter::once(declaration).chain(exports).find(|range| {
            range.start <= statement.start_byte() && statement.end_byte() <= range.end
        })?;
        marker.get_or_insert_with(|| range.clone());
    }
    marker.map(|range| {
        let replacement = if buffer
            .slice(range.end - 1..range.end)
            .is_ok_and(|tail| tail.to_string() == "\n")
        {
            "export {};\n"
        } else {
            "export {};"
        };
        (range, replacement)
    })
}

fn export_ranges(root: Node<'_>, name: &str, buffer: &Buffer) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for statement in root.named_children(&mut root.walk()) {
        if statement.kind() != "export_statement"
            || statement.child_by_field_name("source").is_some()
        {
            continue;
        }
        let Some(clause) = statement
            .named_children(&mut statement.walk())
            .find(|node| node.kind() == "export_clause")
        else {
            continue;
        };
        let specs: Vec<_> = clause
            .named_children(&mut clause.walk())
            .filter(|node| node.kind() == "export_specifier")
            .collect();
        let remove = |spec: Node<'_>| {
            spec.child_by_field_name("name")
                .is_some_and(|node| text(buffer, node) == name)
        };
        if !specs.is_empty() && specs.iter().copied().all(remove) {
            ranges.push(whole_line(statement.byte_range(), buffer));
            continue;
        }
        let mut index = 0;
        while index < specs.len() {
            if !remove(specs[index]) {
                index += 1;
                continue;
            }
            let start = index;
            while index < specs.len() && remove(specs[index]) {
                index += 1;
            }
            if let Some(next) = specs.get(index) {
                ranges.push(specs[start].start_byte()..next.start_byte());
            } else {
                ranges.push(specs[start - 1].end_byte()..specs[index - 1].end_byte());
            }
        }
    }
    ranges
}

fn whole_line(range: Range<usize>, buffer: &Buffer) -> Range<usize> {
    let start = buffer.line_to_byte(buffer.byte_to_line(range.start));
    let end = buffer.line_to_byte(buffer.byte_to_line(range.end) + 1);
    let blank = |range| {
        buffer
            .chunks(range)
            .is_ok_and(|mut chunks| chunks.all(|text| text.trim().is_empty()))
    };
    if blank(start..range.start) && blank(range.end..end) {
        start..end
    } else {
        range
    }
}

fn text(buffer: &Buffer, node: Node<'_>) -> String {
    buffer.slice(node.byte_range()).unwrap().to_string()
}

/// Only matches inside comment and string syntax are text occurrences.
pub fn text_occurrence(tree: &TreeSnapshot, range: Range<usize>) -> bool {
    tree.0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end)
        .is_some_and(|node| {
            matches!(
                node.kind(),
                "comment" | "string" | "string_fragment" | "jsx_text"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn inspect(src: &str, name: &str) -> Result<Removal, Refusal> {
        let buffer = Buffer::new(src);
        let syntax = SyntaxState::new(language_for_path("file.ts").unwrap(), &buffer).unwrap();
        removable_at(&syntax.snapshot(), &buffer, src.find(name).unwrap())
    }

    #[test]
    fn removes_declarations_with_their_export_wrappers() {
        for src in [
            "export function gone() {}\n",
            "export class gone {}\n",
            "export const gone = 1;\n",
            "export type gone = number;\n",
            "export interface gone {}\n",
            "export enum gone { One }\n",
        ] {
            let removal = inspect(src, "gone").unwrap();
            assert_eq!(&src[removal.declaration], src);
            assert!(!removal.parameter);
        }
    }

    #[test]
    fn class_members_and_parameters_are_distinct() {
        for (src, expected) in [
            ("class C {\n  gone = 1;\n}\n", "  gone = 1;\n"),
            ("class C {\n  gone() {}\n}\n", "  gone() {}\n"),
            (
                "class C {\n  get gone() { return 1; }\n}\n",
                "  get gone() { return 1; }\n",
            ),
        ] {
            assert_eq!(&src[inspect(src, "gone").unwrap().declaration], expected);
        }
        assert!(
            inspect("function f(gone: number, keep: number) {}", "gone")
                .unwrap()
                .parameter
        );
    }

    #[test]
    fn removes_only_local_export_specifiers() {
        let src = "const gone = 1;\nexport { gone as a, gone as b, keep };\nexport { gone };\nexport { gone } from './elsewhere';\n";
        let removal = inspect(src, "gone").unwrap();
        assert_eq!(
            removal
                .exports
                .into_iter()
                .map(|range| &src[range])
                .collect::<Vec<_>>(),
            ["gone as a, gone as b, ", "export { gone };\n"]
        );
    }

    #[test]
    fn refuses_unsupported_bindings_and_declarations() {
        for (src, refusal) in [
            ("enum E { gone = 1 }", Refusal::EnumMember),
            ("enum E { gone }", Refusal::EnumMember),
            ("namespace gone {}", Refusal::Namespace),
            (
                "function gone(x: string): void;\nfunction gone(x: string) {}",
                Refusal::Overload,
            ),
            ("const { gone } = original;", Refusal::Binding),
            ("const gone = 1, keep = 2;", Refusal::Binding),
        ] {
            assert_eq!(inspect(src, "gone"), Err(refusal), "{src}");
        }
    }
}
