//! Find declaration and member names near a caret in a JavaScript or TypeScript tree.
use crate::TreeSnapshot;
use tree_sitter::Node;

/// The first member start strictly after the caret.
pub fn next_member(tree: &TreeSnapshot, byte: usize) -> Option<usize> {
    neighbor(tree, byte, true)
}

/// The last member start strictly before the caret.
pub fn previous_member(tree: &TreeSnapshot, byte: usize) -> Option<usize> {
    neighbor(tree, byte, false)
}

fn neighbor(tree: &TreeSnapshot, byte: usize, forward: bool) -> Option<usize> {
    if !forward && byte == 0 {
        return None;
    }
    let mut cursor = tree.0.walk();
    let mut best = None;
    loop {
        let node = cursor.node();
        #[cfg(test)]
        MEMBER_NODE_VISITS.set(MEMBER_NODE_VISITS.get() + 1);

        // A decorator can contain a member before its enclosing declaration's name.
        // Keep looking until the remaining subtrees cannot beat the best start.
        if best.is_some_and(|start| {
            if forward {
                node.start_byte() >= start
            } else {
                node.end_byte() <= start
            }
        }) {
            return best;
        }
        let can_reach_caret_side = if forward {
            node.end_byte() > byte
        } else {
            node.start_byte() < byte
        };
        if can_reach_caret_side {
            if let Some(start) = member_start(node)
                && if forward {
                    start > byte && best.is_none_or(|prior| start < prior)
                } else {
                    start < byte && best.is_none_or(|prior| start > prior)
                }
            {
                best = Some(start);
            }
            // Seek into the branch at the caret and skip siblings on its far side.
            let descended = if forward {
                cursor.goto_first_child_for_byte(byte).is_some()
            } else {
                (byte <= node.end_byte() && cursor.goto_first_child_for_byte(byte - 1).is_some())
                    || cursor.goto_last_child()
            };
            if descended {
                continue;
            }
        }
        loop {
            let advanced = if forward {
                cursor.goto_next_sibling()
            } else {
                cursor.goto_previous_sibling()
            };
            if advanced {
                break;
            }
            if !cursor.goto_parent() {
                return best;
            }
        }
    }
}

fn member_start(node: Node<'_>) -> Option<usize> {
    let name_field = match node.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "function_signature"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "method_definition"
        | "method_signature"
        | "abstract_method_signature"
        | "public_field_definition"
        | "property_signature" => "name",
        "field_definition" => "property",
        "variable_declarator"
            if node.parent().is_some_and(|parent| {
                parent.kind() == "lexical_declaration"
                    && parent
                        .child_by_field_name("kind")
                        .is_some_and(|kind| matches!(kind.kind(), "const" | "let"))
            }) && node.child_by_field_name("value").is_some_and(|value| {
                matches!(
                    value.kind(),
                    "arrow_function" | "function_expression" | "generator_function"
                )
            }) =>
        {
            "name"
        }
        // The grammars put anonymous default-export declarations in the value field.
        "function_expression" | "generator_function" | "class"
            if node.parent().is_some_and(|parent| {
                parent.kind() == "export_statement"
                    && parent.child_by_field_name("value") == Some(node)
            }) =>
        {
            "name"
        }
        _ => return None,
    };
    Some(
        node.child_by_field_name(name_field)
            .filter(|name| !name.is_missing())
            .unwrap_or(node)
            .start_byte(),
    )
}

#[cfg(test)]
thread_local! {
    static MEMBER_NODE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use std::fmt::Write;
    use tempest_text::Buffer;

    fn parse(path: &str, source: &str) -> TreeSnapshot {
        let language = language_for_path(path).unwrap();
        let syntax = SyntaxState::new(language, &Buffer::new(source)).unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{source}");
        syntax.snapshot()
    }

    #[test]
    fn typescript_declaration_kinds_are_member_stops() {
        for (source, name) in [
            ("function target() {}", "target"),
            ("function* target() {}", "target"),
            ("declare function target(): void;", "target"),
            ("class Target {}", "Target"),
            ("abstract class Target {}", "Target"),
            ("interface Target {}", "Target"),
            ("enum Target {}", "Target"),
            ("type Target = string;", "Target"),
            ("class Host { async target() {} }", "target"),
            ("interface Host { target(): void }", "target"),
            ("abstract class Host { abstract target(): void; }", "target"),
            ("class Host { private target = 0; }", "target"),
            ("interface Host { readonly target: string }", "target"),
            ("const target = () => 0;", "target"),
            ("let target = function () {};", "target"),
            ("const target = function* () {};", "target"),
        ] {
            let tree = parse("a.ts", source);
            let stop = source.find(name).unwrap();
            assert_eq!(next_member(&tree, stop - 1), Some(stop), "{source}");
            assert_eq!(previous_member(&tree, source.len()), Some(stop), "{source}");
        }
    }

    #[test]
    fn plain_const_is_not_a_member() {
        let source = "const x = 1;\nfunction later() {}";
        let tree = parse("a.ts", source);
        let later = source.find("later").unwrap();
        assert_eq!(next_member(&tree, 0), Some(later));
        assert_eq!(previous_member(&tree, later), None);
    }

    #[test]
    fn var_function_initializer_is_not_a_member() {
        let source = "var fn = () => 0;\nlet plain = 0;";
        let tree = parse("a.ts", source);
        assert_eq!(next_member(&tree, 0), None);
        assert_eq!(previous_member(&tree, source.len()), None);
    }

    #[test]
    fn exported_async_declaration_stops_at_its_name() {
        let source = "export async function target() {}";
        let tree = parse("a.ts", source);
        let name = source.find("target").unwrap();
        assert_eq!(next_member(&tree, 0), Some(name));
        assert_eq!(previous_member(&tree, name), None);
        assert_eq!(previous_member(&tree, name + 1), Some(name));
    }

    #[test]
    fn anonymous_default_declaration_stops_at_node_start() {
        let source = "export default function () {}";
        let tree = parse("a.ts", source);
        let start = source.find("function").unwrap();
        assert_eq!(next_member(&tree, 0), Some(start));
        assert_eq!(previous_member(&tree, source.len()), Some(start));
    }

    #[test]
    fn nested_members_are_in_document_order_in_both_directions() {
        let source = "class Outer { method() { function inner() {} } field = 0; }";
        let tree = parse("a.ts", source);
        let stops = ["Outer", "method", "inner", "field"].map(|name| source.find(name).unwrap());
        let mut byte = 0;
        for stop in stops {
            assert_eq!(next_member(&tree, byte), Some(stop));
            byte = stop;
        }
        byte = source.len();
        for stop in stops.into_iter().rev() {
            assert_eq!(previous_member(&tree, byte), Some(stop));
            byte = stop;
        }
    }

    #[test]
    fn next_from_inside_body_moves_to_next_member() {
        let source = "function first() { return 0; }; function second() {}";
        let tree = parse("a.ts", source);
        assert_eq!(
            next_member(&tree, source.find("return").unwrap()),
            source.find("second")
        );
    }

    #[test]
    fn previous_from_inside_body_moves_to_its_own_name() {
        let source = "function first() {}; function second() { return 0; }";
        let tree = parse("a.ts", source);
        assert_eq!(
            previous_member(&tree, source.find("return").unwrap()),
            source.find("second")
        );
    }

    #[test]
    fn previous_at_name_moves_to_member_before_it() {
        let source = "function first() {}; function second() {}";
        let tree = parse("a.ts", source);
        assert_eq!(
            previous_member(&tree, source.find("second").unwrap()),
            source.find("first")
        );
    }

    #[test]
    fn member_navigation_does_not_wrap() {
        let source = "const only = () => 0;";
        let tree = parse("a.ts", source);
        let only = source.find("only").unwrap();
        assert_eq!(previous_member(&tree, only), None);
        assert_eq!(previous_member(&tree, 0), None);
        assert_eq!(next_member(&tree, only), None);
        assert_eq!(next_member(&tree, source.len()), None);
    }

    #[test]
    fn javascript_class_fields_and_methods_use_their_names() {
        let source = "class Example { static field = 1; method() {} }";
        let tree = parse("a.js", source);
        let field = source.find("field").unwrap();
        let method = source.find("method").unwrap();
        assert_eq!(next_member(&tree, field - 1), Some(field));
        assert_eq!(next_member(&tree, field), Some(method));
        assert_eq!(previous_member(&tree, method), Some(field));
    }

    #[test]
    fn tsx_arrow_function_is_a_stop() {
        let source = "const Component = () => <div>Hi</div>;";
        let tree = parse("a.tsx", source);
        let component = source.find("Component").unwrap();
        assert_eq!(next_member(&tree, 0), Some(component));
        assert_eq!(previous_member(&tree, source.len()), Some(component));
    }

    #[test]
    fn adjacent_member_walk_visits_a_bounded_number_of_nodes() {
        let mut source = String::new();
        for row in 0..50_000 {
            writeln!(source, "function member{row}() {{ return 0; }}").unwrap();
        }
        let tree = parse("a.ts", &source);
        let first = source.find("member24999").unwrap();
        let second = source.find("member25000").unwrap();
        for (search, from, expected) in [
            (next_member as fn(&TreeSnapshot, usize) -> _, first, second),
            (previous_member, second, first),
        ] {
            MEMBER_NODE_VISITS.set(0);
            assert_eq!(search(&tree, from), Some(expected));
            let visits = MEMBER_NODE_VISITS.get();
            println!("member traversal: {visits} visits (bound 64)");
            assert!((1..=64).contains(&visits));
        }
    }
}
