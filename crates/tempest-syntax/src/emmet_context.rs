//! Syntax positions where Tab is allowed to expand an Emmet abbreviation.

use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

use crate::TreeSnapshot;

fn at(tree: &TreeSnapshot, byte: usize) -> Option<Node<'_>> {
    tree.0.root_node().descendant_for_byte_range(byte, byte + 1)
}

fn ancestors(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(Some(node), Node::parent)
}

fn blocked(kind: &str) -> bool {
    kind.contains("comment")
        || kind.contains("string")
        || matches!(kind, "attribute_value" | "raw_text" | "import_statement")
}

fn blocked_at(tree: &TreeSnapshot, byte: usize) -> bool {
    at(tree, byte).is_some_and(|node| {
        ancestors(node).any(|node| {
            blocked(node.kind()) || matches!(node.kind(), "\"" | "'" | "`" | "/*" | "<!--")
        })
    })
}

fn inside_unclosed_comment(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
    open: &str,
    close: &str,
) -> bool {
    let root = tree.0.root_node();
    if !root.has_error() {
        return false;
    }
    let start = at(tree, byte)
        .and_then(|node| ancestors(node).filter(Node::is_error).last())
        .unwrap_or(root)
        .start_byte();
    let Ok(prefix) = buffer.slice(start..byte) else {
        return false;
    };
    let prefix = prefix.to_string();
    let Some(opening) = prefix.rfind(open) else {
        return false;
    };
    !prefix[opening..].contains(close)
        && !at(tree, start + opening).is_some_and(|node| {
            ancestors(node).any(|node| {
                node.kind().contains("string")
                    || matches!(node.kind(), "attribute_value" | "raw_text")
            })
        })
}

pub fn html(tree: &TreeSnapshot, buffer: &Buffer, range: Range<usize>) -> bool {
    !range.is_empty()
        && !inside_unclosed_comment(tree, buffer, range.start, "<!--", "-->")
        && [range.start, range.end - 1].into_iter().all(|byte| {
            !blocked_at(tree, byte)
                && at(tree, byte).is_some_and(|node| {
                    !ancestors(node).any(|node| {
                        matches!(
                            node.kind(),
                            "start_tag"
                                | "end_tag"
                                | "erroneous_end_tag"
                                | "self_closing_tag"
                                | "attribute"
                                | "tag_name"
                                | "script_element"
                                | "style_element"
                                | "doctype"
                        )
                    })
                })
        })
}

pub fn css(tree: &TreeSnapshot, buffer: &Buffer, range: Range<usize>) -> bool {
    if range.is_empty()
        || blocked_at(tree, range.start)
        || blocked_at(tree, range.end - 1)
        || inside_unclosed_comment(tree, buffer, range.start, "/*", "*/")
    {
        return false;
    }
    let Some(node) = at(tree, range.start) else {
        return false;
    };
    for node in ancestors(node) {
        match node.kind() {
            "declaration" => {
                // The renderer inserts complete declarations. An existing
                // declaration already has its own property/value separator.
                if node
                    .children(&mut node.walk())
                    .any(|child| child.kind() == ":" && !child.is_missing())
                {
                    return false;
                }
            }
            "selectors"
            | "arguments"
            | "at_keyword"
            | "variable"
            | "media_statement"
            | "supports_statement"
            | "scope_statement"
            | "at_rule"
            | "keyframes_statement" => return false,
            "block" => {
                let Some(owner) = node.parent() else {
                    return false;
                };
                return !matches!(
                    owner.kind(),
                    "media_statement" | "supports_statement" | "scope_statement"
                ) || ancestors(owner).any(|outer| outer.kind() == "rule_set");
            }
            "ERROR" => {
                // Incomplete declarations can recover as an ERROR directly under
                // the rule or stylesheet, with the opening brace as a child.
                let mut cursor = node.walk();
                if node
                    .children(&mut cursor)
                    .any(|child| child.kind() == "{" && child.start_byte() < range.start)
                {
                    return !node.children(&mut node.walk()).any(|child| {
                        matches!(child.kind(), ":" | "/*") && child.start_byte() < range.start
                    });
                }
            }
            _ => {}
        }
    }
    false
}

pub fn jsx(tree: &TreeSnapshot, buffer: &Buffer, range: Range<usize>, head: &str) -> bool {
    if range.is_empty()
        || blocked_at(tree, range.start)
        || blocked_at(tree, range.end - 1)
        || inside_unclosed_comment(tree, buffer, range.start, "/*", "*/")
    {
        return false;
    }
    let Some(node) = at(tree, range.start) else {
        return false;
    };
    let children = crate::structure::among_jsx_children(tree, range.start)
        && crate::structure::among_jsx_children(tree, range.end - 1);
    if !children && !jsx_start(node, buffer, &range, head) {
        return false;
    }
    !has_binding(tree.0.root_node(), buffer, head)
}

fn jsx_start(node: Node<'_>, buffer: &Buffer, range: &Range<usize>, head: &str) -> bool {
    ancestors(node).any(|node| {
        if node.kind() == "parenthesized_expression" {
            return whole_parenthesized(node, buffer, range);
        }
        if node.is_error()
            && node.start_byte() == range.start
            && node
                .parent()
                .is_some_and(|parent| matches!(parent.kind(), "program" | "statement_block"))
            && statement_starts_line(buffer, range.start)
        {
            // The script grammars recover an implicit div's dot separately
            // and its hash as a private identifier.
            match node.child(0).map(|child| child.kind()) {
                Some(".") if node.end_byte() == range.start + 1 => {
                    return node.next_named_sibling().is_some_and(|next| {
                        next.kind() == "expression_statement"
                            && next.start_byte() == node.end_byte()
                            && next
                                .named_child(0)
                                .is_some_and(|expression| expression.end_byte() == range.end)
                    });
                }
                Some("private_property_identifier") if node.end_byte() == range.end => return true,
                _ => {}
            }
        }
        if node.byte_range() != *range {
            return false;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        match parent.kind() {
            "ERROR" if node.end_byte() == parent.end_byte() => {
                node.prev_sibling().is_some_and(|opening| {
                    opening.kind() == "("
                        && opening
                            .prev_sibling()
                            .is_none_or(|before| matches!(before.kind(), "return" | "=>" | "="))
                })
            }
            "expression_statement" => {
                // A standalone statement can start JSX, but ambiguous tag names
                // require an explicit JSX position (children or a wrapper).
                !ambiguous_at_statement_start(head) && statement_starts_line(buffer, range.start)
            }
            _ => false,
        }
    })
}

fn statement_starts_line(buffer: &Buffer, byte: usize) -> bool {
    buffer
        .chunks(buffer.line_to_byte(buffer.byte_to_line(byte))..byte)
        .is_ok_and(|prefix| prefix.flat_map(str::chars).all(char::is_whitespace))
}

fn whole_parenthesized(node: Node<'_>, buffer: &Buffer, range: &Range<usize>) -> bool {
    let Some(open) = node.child(0).filter(|child| child.kind() == "(") else {
        return false;
    };
    let Some(close) = node
        .child(node.child_count() - 1)
        .filter(|child| child.kind() == ")")
    else {
        return false;
    };
    if open.end_byte() > range.start
        || close.start_byte() < range.end
        || ![open.end_byte()..range.start, range.end..close.start_byte()]
            .into_iter()
            .all(|gap| {
                buffer
                    .chunks(gap)
                    .is_ok_and(|chunks| chunks.flat_map(str::chars).all(char::is_whitespace))
            })
    {
        return false;
    }
    ancestors(node)
        .find(|node| node.kind() != "parenthesized_expression")
        .is_some_and(|outer| {
            matches!(
                outer.kind(),
                "expression_statement"
                    | "return_statement"
                    | "arrow_function"
                    | "variable_declarator"
            )
        })
}

fn ambiguous_at_statement_start(head: &str) -> bool {
    head.len() == 1
        || matches!(
            head,
            "data"
                | "title"
                | "label"
                | "header"
                | "main"
                | "section"
                | "table"
                | "form"
                | "input"
                | "select"
                | "option"
                | "map"
                | "object"
                | "time"
                | "code"
                | "var"
                | "link"
                | "style"
                | "source"
                | "track"
                | "menu"
                | "output"
                | "address"
                | "summary"
        )
}

fn has_binding(root: Node<'_>, buffer: &Buffer, head: &str) -> bool {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if matches!(
            node.kind(),
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern"
        ) && node.end_byte() - node.start_byte() == head.len()
            && binding_identifier(node)
            && buffer
                .slice(node.byte_range())
                .is_ok_and(|text| text.to_string() == head)
        {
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

fn binding_identifier(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        let field = match parent.kind() {
            "variable_declarator"
            | "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "enum_declaration"
            | "type_alias_declaration"
            | "interface_declaration"
            | "function_signature"
            | "type_parameter"
            | "function_expression"
            | "class"
            | "internal_module" => "name",
            "arrow_function" | "catch_clause" => "parameter",
            "required_parameter" | "optional_parameter" => {
                return parent
                    .child_by_field_name("pattern")
                    .or_else(|| parent.child_by_field_name("name"))
                    == Some(node);
            }
            "for_in_statement" if parent.child_by_field_name("kind").is_some() => "left",
            "import_alias" => return parent.named_child(0) == Some(node),
            "import_specifier" => {
                return parent
                    .child_by_field_name("alias")
                    .or_else(|| parent.child_by_field_name("name"))
                    == Some(node);
            }
            "pair_pattern" if parent.child_by_field_name("value") == Some(node) => {
                node = parent;
                continue;
            }
            "assignment_pattern" | "object_assignment_pattern"
                if parent.child_by_field_name("left") == Some(node) =>
            {
                node = parent;
                continue;
            }
            "object_pattern" | "array_pattern" | "rest_pattern" => {
                node = parent;
                continue;
            }
            "formal_parameters" | "import_clause" | "namespace_import" => return true,
            _ => return false,
        };
        return parent.child_by_field_name(field) == Some(node);
    }
    false
}
