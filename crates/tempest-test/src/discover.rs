use std::path::Path;

use tempest_syntax::{LanguageConfig, is_json_family, language_for_path};
use tree_sitter::{Node, Parser};

use crate::{Modifier, NodeKind, RunnerKind, TestNode};

/// List test declarations in the supplied JavaScript or TypeScript text.
pub fn list_tests(path: &Path, source: &str) -> Vec<TestNode> {
    list_tests_for(RunnerKind::Jest, path, source)
}

/// List test declarations for the selected runner.
pub fn list_tests_for(runner: RunnerKind, path: &Path, source: &str) -> Vec<TestNode> {
    if runner == RunnerKind::Pytest {
        return crate::pytest::list_tests(path, source);
    }
    if runner == RunnerKind::Cargo {
        return crate::discover_rust::list_tests(path, source);
    }
    let Some(language) = discovery_language(path) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut tests = Vec::new();
    walk(tree.root_node(), source, runner, &mut tests);
    tests
}

fn discovery_language(path: &Path) -> Option<&'static LanguageConfig> {
    if path.extension().is_some_and(|extension| extension == "rs") {
        return None;
    }
    language_for_path(path).filter(|language| !is_json_family(language.id))
}

fn walk(node: Node<'_>, source: &str, runner: RunnerKind, tests: &mut Vec<TestNode>) {
    if node.kind() == "call_expression" {
        if runner == RunnerKind::Playwright {
            if let Some(members) = playwright_members(node, source) {
                tests.extend(playwright_test(node, source, &members));
                return;
            }
        } else if let Some(test) = test_call(node, source, runner) {
            tests.push(test);
            return;
        }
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
    let callee = source.get(callee.byte_range())?;
    let kind = match callee {
        "describe" | "suite" => NodeKind::Suite,
        "it" | "test" => NodeKind::Test,
        "fdescribe" | "xdescribe" if runner == RunnerKind::Karma => {
            modifier = Some(karma_modifier(callee));
            NodeKind::Suite
        }
        "fit" | "xit" if runner == RunnerKind::Karma => {
            modifier = Some(karma_modifier(callee));
            NodeKind::Test
        }
        "context" if matches!(runner, RunnerKind::Mocha | RunnerKind::Cypress) => NodeKind::Suite,
        "specify" if matches!(runner, RunnerKind::Mocha | RunnerKind::Cypress) => NodeKind::Test,
        _ => return None,
    };
    build_node(call, source, runner, kind, modifier, dynamic, false)
}

fn karma_modifier(callee: &str) -> Modifier {
    if callee.starts_with('f') {
        Modifier::Only
    } else {
        Modifier::Skip
    }
}

fn playwright_members<'a>(call: Node<'_>, source: &'a str) -> Option<Vec<&'a str>> {
    let mut callee = call.child_by_field_name("function")?;
    let mut members = Vec::new();
    while callee.kind() == "member_expression" {
        let property = callee.child_by_field_name("property")?;
        members.push(source.get(property.byte_range())?);
        callee = callee.child_by_field_name("object")?;
    }
    if callee.kind() != "identifier" || source.get(callee.byte_range())? != "test" {
        return None;
    }
    members.reverse();
    Some(members)
}

fn playwright_test(call: Node<'_>, source: &str, members: &[&str]) -> Option<TestNode> {
    let (kind, modifier, literal_title) = match members {
        [] => (NodeKind::Test, None, false),
        ["only"] => (NodeKind::Test, Some(Modifier::Only), false),
        ["skip" | "fixme"] => (NodeKind::Test, Some(Modifier::Skip), true),
        ["describe"] | ["describe", "serial" | "parallel"] => (NodeKind::Suite, None, false),
        ["describe", "only"] | ["describe", "serial" | "parallel", "only"] => {
            (NodeKind::Suite, Some(Modifier::Only), false)
        }
        ["describe", "skip" | "fixme"] => (NodeKind::Suite, Some(Modifier::Skip), false),
        _ => return None,
    };
    build_node(
        call,
        source,
        RunnerKind::Playwright,
        kind,
        modifier,
        false,
        literal_title,
    )
}

fn build_node(
    call: Node<'_>,
    source: &str,
    runner: RunnerKind,
    kind: NodeKind,
    modifier: Option<Modifier>,
    dynamic: bool,
    literal_title: bool,
) -> Option<TestNode> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let name = arguments
        .named_children(&mut cursor)
        .find(|node| !node.is_extra())
        .and_then(|node| string_name(node, source));
    if literal_title && name.is_none() {
        return None;
    }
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

pub(crate) fn string_name(node: Node<'_>, source: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jsonc_config_is_not_a_test_file() {
        for (name, id) in [("tsconfig.json", "jsonc"), (".babelrc", "json5")] {
            let path = Path::new(name);
            assert_eq!(
                language_for_path(path).map(|language| language.id),
                Some(id)
            );
            assert!(discovery_language(path).is_none());
            assert!(list_tests(path, r#"test("example", () => {});"#).is_empty());
        }
    }
}
