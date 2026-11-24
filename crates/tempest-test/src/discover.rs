use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::{Modifier, NodeKind, TestNode};

/// List test declarations in the supplied JavaScript or TypeScript text.
pub fn list_tests(path: &Path, source: &str) -> Vec<TestNode> {
    let Some(language) = tempest_syntax::language_for_path(path) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    if language.id == "json" || parser.set_language(&language.grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut tests = Vec::new();
    walk(tree.root_node(), source, &mut tests);
    tests
}

fn walk(node: Node<'_>, source: &str, tests: &mut Vec<TestNode>) {
    if node.kind() == "call_expression"
        && let Some(test) = test_call(node, source)
    {
        tests.push(test);
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, source, tests);
    }
}

fn test_call(call: Node<'_>, source: &str) -> Option<TestNode> {
    let mut callee = call.child_by_field_name("function")?;
    let mut dynamic = false;
    let mut modifier = None;
    while callee.kind() == "call_expression" {
        dynamic = true;
        callee = callee.child_by_field_name("function")?;
    }
    while callee.kind() == "member_expression" {
        let property = callee.child_by_field_name("property")?;
        match source.get(property.byte_range())? {
            "only" => modifier = Some(Modifier::Only),
            "skip" => modifier = Some(Modifier::Skip),
            "todo" => modifier = Some(Modifier::Todo),
            "each" => dynamic = true,
            _ => {}
        }
        callee = callee.child_by_field_name("object")?;
    }
    if callee.kind() != "identifier" {
        return None;
    }
    let kind = match source.get(callee.byte_range())? {
        "describe" | "suite" => NodeKind::Suite,
        "it" | "test" => NodeKind::Test,
        _ => return None,
    };
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let name = arguments
        .named_children(&mut cursor)
        .find(|node| !node.is_extra())
        .and_then(|node| string_name(node, source));
    let mut children = Vec::new();
    if kind == NodeKind::Suite {
        walk(arguments, source, &mut children);
    }
    Some(TestNode {
        kind,
        dynamic: dynamic || name.is_none(),
        name,
        modifier,
        line: u32::try_from(call.start_position().row + 1).ok()?,
        children,
    })
}

fn string_name(node: Node<'_>, source: &str) -> Option<String> {
    match node.kind() {
        "string" => {}
        "template_string" => {
            let mut cursor = node.walk();
            if node
                .named_children(&mut cursor)
                .any(|child| child.kind() == "template_substitution")
            {
                return None;
            }
        }
        _ => return None,
    }
    let literal = source.get(node.byte_range())?;
    if node.has_error() || literal.len() < 2 {
        return None;
    }
    let mut input = literal.get(1..literal.len() - 1)?.chars();
    let mut name = String::new();
    while let Some(ch) = input.next() {
        name.push(if ch == '\\' {
            match input.next()? {
                'n' => '\n',
                't' => '\t',
                escaped => escaped,
            }
        } else {
            ch
        });
    }
    Some(name)
}
