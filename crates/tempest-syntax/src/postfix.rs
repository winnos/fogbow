//! Expression boundaries for postfix completion in JavaScript and TypeScript.
use std::ops::Range;

use tempest_text::Buffer;
use tree_sitter::{InputEdit, Node, Parser, Point};

use crate::parse::{TreeSnapshot, parse_buffer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    Other,
    Array,
    Arguments,
    Object,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub range: Range<usize>,
    pub primary: bool,
    pub constructor: bool,
    pub parent: Parent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub candidates: Vec<Candidate>,
    pub whole_statement: bool,
    pub return_allowed: bool,
    pub unbraced_body: bool,
    pub would_capture_else: bool,
    pub await_allowed: bool,
    pub object_entry: bool,
}

pub fn context(tree: &TreeSnapshot, buffer: &Buffer, dot_byte: usize) -> Option<Context> {
    let root = tree.0.root_node();
    let dot = dot_token(root, dot_byte)?;
    if let Some(found) = member_context(dot, false) {
        return Some(found);
    }

    // At a bare dot the parser sometimes recovers with ERROR instead of a
    // missing member name. Repair just that token and reuse the existing tree.
    let after_dot = dot.end_byte();
    let mut parser = Parser::new();
    parser.set_language(&tree.0.language()).ok()?;
    let mut repaired = buffer.snapshot();
    let mut old = tree.0.clone();
    if let Some(object) = dot
        .parent()
        .filter(|node| node.is_error())
        .and_then(|node| node.parent())
        .filter(|node| node.kind() == "object")
    {
        // An unfinished spread template in an object is not a property yet.
        // Parse its expression as an array element using same-width delimiters.
        let close = object.end_byte().checked_sub(1)?;
        if buffer.slice(close..close + 1).ok()?.to_string() != "}" {
            return None;
        }
        for (byte, delimiter) in [(object.start_byte(), "["), (close, "]")] {
            repaired.delete(byte..byte + 1).ok()?;
            repaired.insert(byte, delimiter).ok()?;
            edit(&mut old, buffer, byte, 1, 1);
        }
        if !buffer
            .chunks(after_dot..buffer.len_bytes())
            .ok()?
            .next()
            .and_then(|text| text.chars().next())
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
        {
            repaired.insert(after_dot, "_").ok()?;
            edit(&mut old, buffer, after_dot, 0, 1);
        }
        let parsed = parse_buffer(&mut parser, &repaired, Some(&old));
        let found = member_context(dot_token(parsed.root_node(), dot_byte)?, true)?;
        return found
            .candidates
            .last()
            .is_some_and(|candidate| candidate.parent == Parent::Object)
            .then_some(found);
    }
    if !dot.parent().is_some_and(|node| node.is_error()) {
        return None;
    }
    repaired.insert(after_dot, "_").ok()?;
    edit(&mut old, buffer, after_dot, 0, 1);
    let parsed = parse_buffer(&mut parser, &repaired, Some(&old));
    member_context(dot_token(parsed.root_node(), dot_byte)?, false)
}

fn dot_token(root: Node<'_>, byte: usize) -> Option<Node<'_>> {
    let dot = root.descendant_for_byte_range(byte, byte.checked_add(1)?)?;
    (dot.kind() == "." && dot.start_byte() == byte).then_some(dot)
}

fn edit(tree: &mut tree_sitter::Tree, buffer: &Buffer, byte: usize, old: usize, new: usize) {
    let start = buffer.byte_to_utf8_position(byte);
    tree.edit(&InputEdit {
        start_byte: byte,
        old_end_byte: byte + old,
        new_end_byte: byte + new,
        start_position: Point::new(start.row, start.column),
        old_end_position: Point::new(start.row, start.column + old),
        new_end_position: Point::new(start.row, start.column + new),
    });
}

fn member_context(dot: Node<'_>, object_entry: bool) -> Option<Context> {
    let member = dot
        .parent()
        .filter(|node| node.kind() == "member_expression")?;
    let object = member.child_by_field_name("object")?;
    if object.is_missing() || object.has_error() || object.kind() == "super" {
        return None;
    }

    let mut candidates = Vec::new();
    let mut node = member;
    let end = member.end_byte();
    let mut statement = None;
    loop {
        let parent = node.parent()?;
        let expression = if node == member { object } else { node };
        candidates.push(Candidate {
            range: node.start_byte()..object.end_byte(),
            primary: primary_expression(expression),
            constructor: matches!(expression.kind(), "identifier" | "member_expression")
                && expression.child_by_field_name("optional_chain").is_none(),
            parent: match parent.kind() {
                "array" if object_entry => Parent::Object,
                "array" => Parent::Array,
                "arguments" => Parent::Arguments,
                "object" => Parent::Object,
                _ => Parent::Other,
            },
        });
        if parent.kind() == "expression_statement" {
            statement = Some(parent);
        }
        if parent.end_byte() != end || !enclosing_expression(parent) {
            break;
        }
        node = parent;
    }

    Some(Context {
        candidates,
        whole_statement: statement.is_some(),
        return_allowed: statement.is_some_and(return_allowed),
        unbraced_body: statement
            .and_then(|node| node.parent())
            .is_some_and(unbraced_body),
        would_capture_else: statement.is_some_and(would_capture_else),
        await_allowed: await_allowed(member),
        object_entry,
    })
}

fn return_allowed(statement: Node<'_>) -> bool {
    for parent in std::iter::successors(statement.parent(), Node::parent) {
        if crate::scope::function(parent) {
            return true;
        }
        if matches!(parent.kind(), "class_body" | "internal_module" | "module") {
            break;
        }
    }
    false
}

fn unbraced_body(parent: Node<'_>) -> bool {
    matches!(
        parent.kind(),
        "if_statement"
            | "else_clause"
            | "for_statement"
            | "for_in_statement"
            | "while_statement"
            | "do_statement"
            | "labeled_statement"
            | "with_statement"
    )
}

fn would_capture_else(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "if_statement" if parent.child_by_field_name("consequence") == Some(node) => {
                if parent.child_by_field_name("alternative").is_some() {
                    return true;
                }
            }
            "if_statement" | "else_clause" => {}
            "for_statement" | "for_in_statement" | "while_statement" | "with_statement"
            | "labeled_statement"
                if parent.child_by_field_name("body") == Some(node) => {}
            _ => break,
        }
        node = parent;
    }
    false
}

fn enclosing_expression(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "arrow_function"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "await_expression"
            | "binary_expression"
            | "new_expression"
            | "sequence_expression"
            | "ternary_expression"
            | "type_assertion"
            | "unary_expression"
            | "update_expression"
            | "yield_expression"
    )
}

fn primary_expression(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "array"
            | "call_expression"
            | "false"
            | "identifier"
            | "member_expression"
            | "meta_property"
            | "null"
            | "number"
            | "object"
            | "parenthesized_expression"
            | "regex"
            | "string"
            | "subscript_expression"
            | "template_string"
            | "this"
            | "true"
            | "undefined"
    )
}

fn await_allowed(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition" => {
                let mut cursor = parent.walk();
                return parent.child_by_field_name("body").is_some_and(|body| {
                    body.start_byte() <= node.start_byte()
                        && parent
                            .children(&mut cursor)
                            .any(|child| child.kind() == "async")
                });
            }
            "class_body" | "internal_module" => return false,
            "program" => {
                let mut cursor = parent.walk();
                return parent
                    .named_children(&mut cursor)
                    .any(|child| matches!(child.kind(), "import_statement" | "export_statement"));
            }
            _ => node = parent,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{language_for_path, parse::SyntaxState};

    fn at(source: &str) -> Option<Context> {
        let dot = source.find('|').unwrap() - 1;
        let buffer = Buffer::new(&source.replace('|', ""));
        let language = language_for_path("postfix.ts").unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        context(&tree, &buffer, dot)
    }

    #[test]
    fn postfix_offers_the_inner_and_outer_expressions_at_a_bare_dot() {
        let found = at("a.b + c.d.|").unwrap();
        assert_eq!(
            found
                .candidates
                .iter()
                .map(|candidate| candidate.range.clone())
                .collect::<Vec<_>>(),
            [6..9, 0..9]
        );
        assert!(found.whole_statement);
        assert!(found.candidates[0].constructor);
        assert!(!found.candidates[1].constructor);
    }

    #[test]
    fn postfix_does_not_take_a_call_on_the_next_line() {
        let found = at("foo.|\nbar()").unwrap();
        assert_eq!(found.candidates.len(), 1);
        assert_eq!(found.candidates[0].range, 0..3);
    }

    #[test]
    fn postfix_reports_statement_parent_and_async_scope() {
        assert!(at("obj.|if;").unwrap().whole_statement);
        assert!(!at("const x = obj.|if;").unwrap().whole_statement);
        assert!(
            at("async function f() { obj.|await; }")
                .unwrap()
                .await_allowed
        );
        assert!(
            !at("async function f() { function g() { obj.|await; } }")
                .unwrap()
                .await_allowed
        );
        assert!(at("export {};\nobj.|await;").unwrap().await_allowed);
        assert!(!at("obj.|await;").unwrap().await_allowed);
        for (source, parent) in [
            ("[obj.|spread]", Parent::Array),
            ("f(obj.|spread)", Parent::Arguments),
            ("const x = {obj.|spread};", Parent::Object),
        ] {
            assert_eq!(at(source).unwrap().candidates[0].parent, parent);
        }
    }

    #[test]
    fn postfix_reports_labeled_and_with_bodies_as_unbraced() {
        for source in ["outer: value.|const;", "with (obj) value.|const;"] {
            let found = at(source).unwrap();
            assert!(found.whole_statement);
            assert!(found.unbraced_body, "{source}");
        }
    }

    #[test]
    fn postfix_ignores_literal_and_comment_dots() {
        for source in [
            "'obj.|if'",
            "`obj.|if`",
            "// obj.|if",
            "/* obj.|if */",
            "1.|0",
        ] {
            assert!(at(source).is_none(), "{source}");
        }
    }

    #[test]
    fn postfix_accepts_jsx_expression_children_in_both_grammars() {
        let source = "const view = <div>{value.not}</div>;";
        let buffer = Buffer::new(source);
        let dot = source.find(".not").unwrap();
        for path in ["view.tsx", "view.jsx"] {
            let language = language_for_path(path).unwrap();
            let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
            let found = context(&tree, &buffer, dot).unwrap();
            assert_eq!(found.candidates[0].range, dot - "value".len()..dot);
            assert!(!found.whole_statement);
        }
    }
}
