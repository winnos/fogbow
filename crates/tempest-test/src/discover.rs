use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::{Modifier, NodeKind, RunnerKind, TestNode};

/// List test declarations in the supplied JavaScript or TypeScript text.
pub fn list_tests(path: &Path, source: &str) -> Vec<TestNode> {
    list_tests_for(RunnerKind::Jest, path, source)
}

/// List JavaScript or TypeScript declarations for the selected runner.
pub fn list_tests_for(runner: RunnerKind, path: &Path, source: &str) -> Vec<TestNode> {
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
    walk(tree.root_node(), source, runner, &mut tests);
    tests
}

fn walk(node: Node<'_>, source: &str, runner: RunnerKind, tests: &mut Vec<TestNode>) {
    if node.kind() == "call_expression"
        && let Some(test) = test_call(node, source, runner)
    {
        tests.push(test);
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, source, runner, tests);
    }
}

fn test_call(call: Node<'_>, source: &str, runner: RunnerKind) -> Option<TestNode> {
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
        "context" if runner == RunnerKind::Mocha => NodeKind::Suite,
        "specify" if runner == RunnerKind::Mocha => NodeKind::Test,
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
        walk(arguments, source, runner, &mut children);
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
    let mut input = literal.get(1..literal.len() - 1)?.chars().peekable();
    let mut name = String::new();
    while let Some(ch) = input.next() {
        if ch != '\\' {
            name.push(ch);
            continue;
        }
        let escaped = match input.next()? {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            '0' if !input.peek().is_some_and(char::is_ascii_digit) => '\0',
            '0'..='9' => return None,
            '\r' => {
                input.next_if_eq(&'\n');
                continue;
            }
            '\n' | '\u{2028}' | '\u{2029}' => continue,
            'x' => char::from_u32(read_hex(&mut input, 2)?)?,
            'u' if input.next_if_eq(&'{').is_some() => {
                let mut value = input.next()?.to_digit(16)?;
                while let Some(digit) = input.next_if(|ch| *ch != '}') {
                    value = value.checked_mul(16)?.checked_add(digit.to_digit(16)?)?;
                }
                input.next_if_eq(&'}')?;
                char::from_u32(value)?
            }
            'u' => {
                let high = read_hex(&mut input, 4)?;
                if (0xd800..=0xdbff).contains(&high) {
                    input.next_if_eq(&'\\')?;
                    input.next_if_eq(&'u')?;
                    let low = read_hex(&mut input, 4)?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return None;
                    }
                    char::from_u32(0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00))?
                } else {
                    char::from_u32(high)?
                }
            }
            escaped => escaped,
        };
        name.push(escaped);
    }
    Some(name)
}

fn read_hex(input: &mut impl Iterator<Item = char>, digits: usize) -> Option<u32> {
    (0..digits).try_fold(0, |value, _| Some(value * 16 + input.next()?.to_digit(16)?))
}
