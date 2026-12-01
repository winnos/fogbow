//! Complete a JavaScript or TypeScript statement using the current syntax tree.

use std::collections::{BTreeMap, HashMap};

use tempest_text::{Buffer, Change, Selection, SelectionSet, Transaction};
use tree_sitter::{Node, TreeCursor};

use crate::{TreeSnapshot, structure::indentation_level};

#[derive(Clone, Copy)]
pub struct Indent {
    pub size: usize,
    pub insert_spaces: bool,
}

/// Detect the convention from the first 200 semicolon-capable statements.
pub fn uses_semicolons(tree: &TreeSnapshot, _buffer: &Buffer) -> bool {
    let mut cursor = tree.0.walk();
    let (mut count, mut explicit) = (0, 0);
    loop {
        let node = cursor.node();
        if takes_semicolon(node) && !node.has_error() && !node.is_missing() {
            count += 1;
            explicit += usize::from(semicolon(node));
            if count == 200 {
                break;
            }
        }
        if !advance(&mut cursor, true) {
            break;
        }
    }
    explicit * 2 >= count
}

fn takes_semicolon(node: Node<'_>) -> bool {
    match node.kind() {
        "lexical_declaration" | "variable_declaration" => !node.parent().is_some_and(|parent| {
            parent.kind() == "for_statement"
                || (parent.is_error() && parent.child(0).is_some_and(|first| first.kind() == "for"))
        }),
        "export_statement" => node.child_by_field_name("declaration").is_none(),
        "expression_statement"
        | "return_statement"
        | "throw_statement"
        | "break_statement"
        | "continue_statement"
        | "debugger_statement"
        | "import_statement"
        | "type_alias_declaration"
        | "do_statement" => true,
        _ => false,
    }
}

fn semicolon(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !child.is_extra())
        .last()
        .is_some_and(|last| last.kind() == ";" && !last.is_missing())
}

fn advance(cursor: &mut TreeCursor<'_>, descend: bool) -> bool {
    if descend && cursor.goto_first_child() {
        return true;
    }
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

/// Return one insertion transaction for the selection set.
pub fn complete_statements(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    selections: &SelectionSet,
    language: &str,
    indent: Indent,
    semicolons: Option<bool>,
) -> Option<Transaction> {
    if !matches!(language, "javascript" | "typescript" | "tsx") || selections.selections.is_empty()
    {
        return None;
    }
    let root = tree.0.root_node();
    let semicolons = semicolons.unwrap_or_else(|| uses_semicolons(tree, buffer));
    let mut heads: Vec<_> = selections
        .selections
        .iter()
        .map(|selection| selection.head)
        .enumerate()
        .collect();
    heads.sort_unstable_by_key(|&(_, head)| std::cmp::Reverse(head));

    let mut completed = HashMap::new();
    // Suffixes precede newlines at the same byte. Carets on the same output
    // line then share the newline insertion and normalize to one selection.
    let mut insertions = BTreeMap::<(usize, bool), (String, usize)>::new();
    let mut positions = vec![(0, true); heads.len()];
    for (index, head) in heads {
        if !buffer.is_char_boundary(head) {
            return None;
        }
        let line = current_line(root, buffer, head)?;
        let literal = multiline_literal_at(root, head);
        let first = line.start + leading(&line.text).len();
        let statement = if let Some(literal) = literal {
            statement_at(root, literal.start_byte(), literal.start_position().row)
        } else if first < line.code_end && !line.comment_only {
            let probe = head.clamp(first, line.code_end - 1);
            statement_at(root, probe, line.row)
        } else {
            None
        };
        if let Some(node) = statement
            && let Some(&position) = completed.get(&node.id())
        {
            positions[index] = position;
            continue;
        }
        let last_byte = statement
            .filter(|&node| !is_header(node) && !node.has_error())
            .or(literal)
            .map_or(0, |node| node.end_byte());
        let last_row = (last_byte > line.end())
            .then(|| current_line(root, buffer, last_byte - 1))
            .flatten();
        let line = last_row.as_ref().unwrap_or(&line);
        let completion = statement
            .and_then(|node| complete_line(tree, buffer, node, line, language, indent, semicolons))
            .unwrap_or_else(|| Completion::below(line.end(), leading(&line.text)));
        if let Some((at, suffix)) = completion.suffix {
            insertions.entry((at, false)).or_insert((suffix, 0));
        }
        let position = (completion.at, true);
        insertions
            .entry(position)
            .or_insert((completion.text, completion.caret));
        positions[index] = position;
        if let Some(node) = statement {
            completed.insert(node.id(), position);
        }
    }

    let mut changes = Vec::with_capacity(insertions.len());
    let mut delta = 0;
    for ((at, _), (text, caret)) in &mut insertions {
        *caret += at + delta;
        delta += text.len();
        changes.push(Change::new(*at..*at, text));
    }
    let mut after = SelectionSet {
        selections: positions
            .into_iter()
            .map(|position| Selection::caret(insertions[&position].1))
            .collect(),
    };
    after.normalize();
    Some(Transaction::new(changes, selections.clone(), after))
}

struct Line {
    row: usize,
    start: usize,
    text: String,
    code_end: usize,
    comment_only: bool,
}

impl Line {
    fn end(&self) -> usize {
        self.start + self.text.len()
    }
}

fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn multiline_literal_at(root: Node<'_>, byte: usize) -> Option<Node<'_>> {
    std::iter::successors(root.descendant_for_byte_range(byte, byte), Node::parent)
        .filter(|node| {
            matches!(node.kind(), "string" | "template_string")
                && !node.has_error()
                && byte < node.end_byte()
                && node.start_position().row < node.end_position().row
        })
        .last()
}

fn current_line(root: Node<'_>, buffer: &Buffer, byte: usize) -> Option<Line> {
    let row = buffer.byte_to_line(byte);
    let start = buffer.line_to_byte(row);
    let mut text = buffer.line(row)?.to_string();
    if text.ends_with('\n') {
        text.pop();
    }
    let first = start + leading(&text).len();
    let comment_only = first < start + text.len()
        && root
            .descendant_for_byte_range(first, start + text.trim_end().len())
            .is_some_and(|node| node.kind() == "comment");
    let mut code = text.trim_end();
    if !code.is_empty()
        && let Some(comment) =
            root.descendant_for_byte_range(start + code.len() - 1, start + code.len())
        && comment.kind() == "comment"
        && comment.start_byte() >= start
        && text[comment.start_byte() - start..].starts_with("//")
    {
        code = text[..comment.start_byte() - start].trim_end();
    }
    let code_end = start + code.len();
    Some(Line {
        row,
        start,
        text,
        code_end,
        comment_only,
    })
}

fn statement_at(root: Node<'_>, byte: usize, row: usize) -> Option<Node<'_>> {
    let mut node = root.descendant_for_byte_range(byte, byte + 1)?;
    let mut header = None;
    loop {
        if (takes_semicolon(node) && recovered_block(node).is_none())
            || (node.is_error() && recovery_statement(node))
        {
            return header.or(Some(node));
        }
        if is_header(node) {
            if let Some(body) = body(node)
                && byte >= body.start_byte()
                && body.start_position().row != row
            {
                return None;
            }
            if !matches!(
                node.kind(),
                "arrow_function" | "function_expression" | "generator_function" | "class"
            ) {
                return Some(node);
            }
            if body(node).is_none_or(is_block) {
                header.get_or_insert(node);
            }
        }
        let Some(parent) = node.parent() else {
            return header;
        };
        node = parent;
    }
}

fn recovery_statement(node: Node<'_>) -> bool {
    node.parent().is_none_or(|parent| {
        matches!(
            parent.kind(),
            "program" | "statement_block" | "class_body" | "switch_case" | "switch_default"
        )
    })
}

struct Completion {
    suffix: Option<(usize, String)>,
    at: usize,
    text: String,
    caret: usize,
}

impl Completion {
    fn below(at: usize, indent: &str) -> Self {
        Self {
            suffix: None,
            at,
            text: format!("\n{indent}"),
            caret: indent.len() + 1,
        }
    }

    fn add_body(&mut self, outer: &str, inner: &str, semicolon: bool) {
        let terminator = if semicolon { ";" } else { "" };
        self.text = format!("\n{inner}\n{outer}}}{terminator}");
        self.caret = inner.len() + 1;
    }
}

fn complete_line(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    node: Node<'_>,
    line: &Line,
    language: &str,
    indent: Indent,
    semicolons: bool,
) -> Option<Completion> {
    let row = node.start_position().row;
    let statement_line = buffer.line(row)?.to_string();
    let base = leading(&statement_line);
    let mut completion = Completion::below(line.end(), base);
    let end = line.code_end.min(node.end_byte());
    let scan = scan_tokens(node, end);

    if scan.open_literal {
        return Some(completion);
    }
    let recovery = node
        .is_error()
        .then(|| recovered_header(node, &scan))
        .flatten();
    let declaration_value = semicolons
        && (recovery == Some(true)
            || node
                .parent()
                .is_some_and(|parent| parent.kind() == "variable_declarator"));
    if let Some(block) = body(node).filter(|block| is_block(*block)) {
        let open = block
            .child(0)
            .filter(|open| open.kind() == "{" && !open.is_missing())?;
        let close = block.child(block.child_count().checked_sub(1)?);
        if close.is_some_and(|close| {
            close.kind() == "}" && !close.is_missing() && close.start_position().row > line.row
        }) && line.row <= open.start_position().row
        {
            let opener_line = current_line(tree.0.root_node(), buffer, open.start_byte())?;
            let (_, inner) = block_indents(tree, buffer, row, language, indent)?;
            let mut inside = Completion::below(opener_line.end(), &inner);
            if opener_line.code_end > open.end_byte() {
                inside.at = open.end_byte();
                inside.text.push('\n');
                inside.text.push_str(&inner);
            }
            return Some(inside);
        }
        if scan.last == "{"
            && node.end_byte() <= line.end()
            && close.is_some_and(|close| close.is_missing())
        {
            let (outer, inner) = block_indents(tree, buffer, row, language, indent)?;
            completion.add_body(&outer, &inner, declaration_value);
        }
        return Some(completion);
    }
    let mut suffix: String = scan.closers.iter().rev().copied().collect();
    let header = recovery.is_some()
        || (is_header(node)
            && body(node).is_none()
            && !semicolon(node)
            && !(node.kind() == "method_signature"
                && node.next_sibling().is_some_and(|next| next.kind() == ";")));
    if header && node.end_byte() <= line.end() {
        let (outer, inner) = block_indents(tree, buffer, row, language, indent)?;
        if scan.last == "{" && suffix == "}" {
            suffix.clear();
        } else if scan.last == "{" {
            return None;
        } else {
            suffix.push_str(" {");
        }
        completion.add_body(&outer, &inner, declaration_value);
    } else if takes_semicolon(node) || (node.is_error() && recovered_statement(&scan)) {
        if semicolons && (!suffix.is_empty() || node.end_byte() <= line.end()) && scan.last != ";" {
            suffix.push(';');
        }
    } else if !is_header(node) {
        return None;
    }
    if !suffix.is_empty() {
        completion.suffix = Some((end, suffix));
    }
    Some(completion)
}

fn block_indents(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    row: usize,
    language: &str,
    indent: Indent,
) -> Option<(String, String)> {
    let level = indentation_level(tree, buffer, row, language)?;
    let unit = if indent.insert_spaces {
        " ".repeat(indent.size)
    } else {
        "\t".to_owned()
    };
    let outer = unit.repeat(level);
    let inner = outer.clone() + &unit;
    Some((outer, inner))
}

fn is_header(node: Node<'_>) -> bool {
    if node.kind() == "method_signature" {
        return node
            .parent()
            .is_some_and(|parent| parent.kind() == "class_body");
    }
    matches!(
        node.kind(),
        "if_statement"
            | "else_clause"
            | "for_statement"
            | "for_in_statement"
            | "while_statement"
            | "function_declaration"
            | "generator_function_declaration"
            | "function_signature"
            | "function_expression"
            | "generator_function"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "method_definition"
            | "arrow_function"
    )
}

fn body(node: Node<'_>) -> Option<Node<'_>> {
    let body = match node.kind() {
        "if_statement" => node.child_by_field_name("consequence"),
        "else_clause" => node
            .named_children(&mut node.walk())
            .find(|child| !child.is_extra()),
        _ => node.child_by_field_name("body"),
    };
    let body = body.filter(|body| !body.is_missing() && body.start_byte() < body.end_byte())?;
    Some(recovered_block(body).unwrap_or(body))
}

fn is_block(node: Node<'_>) -> bool {
    matches!(node.kind(), "statement_block" | "class_body" | "object")
}

fn recovered_block(node: Node<'_>) -> Option<Node<'_>> {
    // Recovery can parse a lone consequence brace as an unfinished object.
    if node.kind() == "expression_statement"
        && node.has_error()
        && node.parent().is_some_and(is_header)
    {
        node.named_child(0).filter(|child| child.kind() == "object")
    } else {
        None
    }
}

// A recovered header also records whether its body is a declaration's value.
fn recovered_header(node: Node<'_>, scan: &Scan<'_>) -> Option<bool> {
    let mut cursor = node.walk();
    let mut tokens = node.children(&mut cursor).filter(|child| !child.is_extra());
    let first = tokens
        .by_ref()
        .find(|child| !matches!(child.kind(), "export" | "default" | "async" | "abstract"))?;
    let declaration = matches!(first.kind(), "const" | "let" | "var");
    let arrow = scan.last == "=>" || (scan.last == "{" && tokens.any(|child| child.kind() == "=>"));
    let function_value = declaration
        && node
            .children(&mut node.walk())
            .any(|child| matches!(child.kind(), "function" | "class"));
    let method = node
        .parent()
        .is_some_and(|parent| parent.kind() == "class_body")
        && node
            .children(&mut node.walk())
            .any(|child| child.kind() == "property_identifier")
        && (scan.closers.contains(&")")
            || node
                .children(&mut node.walk())
                .any(|child| child.kind() == "formal_parameters"));
    (matches!(
        first.kind(),
        "if" | "else" | "for" | "while" | "function" | "class"
    ) || arrow
        || function_value
        || method)
        .then_some(declaration)
}

fn recovered_statement(scan: &Scan<'_>) -> bool {
    matches!(
        scan.first,
        "const"
            | "let"
            | "var"
            | "return"
            | "throw"
            | "import"
            | "export"
            | "identifier"
            | "this"
            | "super"
            | "new"
            | "("
            | "["
    ) && (!scan.closers.is_empty() || matches!(scan.last, ")" | "]" | "}"))
}

#[derive(Default)]
struct Scan<'tree> {
    first: &'tree str,
    last: &'tree str,
    closers: Vec<&'static str>,
    open_literal: bool,
}

fn scan_tokens(node: Node<'_>, end: usize) -> Scan<'_> {
    let mut scan = Scan::default();
    let mut cursor = node.walk();
    loop {
        let token = cursor.node();
        if token.start_byte() >= end {
            break;
        }
        let kind = token.kind();
        let opaque = matches!(
            kind,
            "string" | "template_string" | "regex" | "comment" | "jsx_text"
        );
        if !token.is_missing() && !opaque && token.child_count() == 0 {
            if scan.first.is_empty() {
                scan.first = kind;
            }
            scan.last = kind;
            match kind {
                "\"" | "'" | "`" => {
                    // Recovery leaves an unmatched quote as a bare token.
                    // A suffix here would become part of the literal.
                    scan.open_literal = true;
                    break;
                }
                "(" | "[" | "{" => {
                    let closer = match kind {
                        "(" => ")",
                        "[" => "]",
                        _ => "}",
                    };
                    if !closed_later(token, closer, end) {
                        scan.closers.push(closer);
                    }
                }
                ")" | "]" | "}" if scan.closers.last() == Some(&kind) => {
                    scan.closers.pop();
                }
                _ => {}
            }
        }
        if !advance(&mut cursor, !opaque) {
            break;
        }
    }
    scan
}

fn closed_later(token: Node<'_>, closer: &str, end: usize) -> bool {
    let Some(parent) = token.parent().filter(|parent| !parent.is_error()) else {
        return false;
    };
    // Matching delimiters of a grammar construct are its direct children.
    // A closer in a nested call (even in a recovered statement) owns that call.
    parent
        .children(&mut parent.walk())
        .any(|child| child.start_byte() >= end && child.kind() == closer && !child.is_missing())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use tempest_text::{Buffer, SelectionSet};

    const SPACES: Indent = Indent {
        size: 2,
        insert_spaces: true,
    };

    fn parse(path: &str, source: &str) -> (Buffer, TreeSnapshot, &'static str) {
        let buffer = Buffer::new(source);
        let language = language_for_path(path).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        (buffer, tree, language.id)
    }

    fn marked(source: &str) -> (String, SelectionSet) {
        let mut text = String::new();
        let mut selections = Vec::new();
        for (index, part) in source.split('|').enumerate() {
            if index != 0 {
                selections.push(tempest_text::Selection::caret(text.len()));
            }
            text.push_str(part);
        }
        (text, SelectionSet { selections })
    }

    fn check(name: &str, path: &str, before: &str, after: &str, indent: Indent) {
        let (source, mut selections) = marked(before);
        let (expected_text, expected_selections) = marked(after);
        let (mut buffer, tree, language) = parse(path, &source);
        let tx = complete_statements(&tree, &buffer, &selections, language, indent, None)
            .unwrap_or_else(|| panic!("{name}: missing transaction"));
        assert_eq!(tx.selections_before, selections, "{name}");
        tx.apply(&mut buffer, &mut selections).unwrap();
        assert_eq!(buffer.to_string(), expected_text, "{name}");
        assert_eq!(selections, expected_selections, "{name}");
    }

    #[test]
    fn each_common_shape_is_completed() {
        for (name, before, after) in [
            ("open call", "foo(a, b|", "foo(a, b);\n|"),
            ("open array", "const x = [1, 2|", "const x = [1, 2];\n|"),
            ("open object", "const o = {a: 1|", "const o = {a: 1};\n|"),
            ("open if", "if (x > 1|", "if (x > 1) {\n  |\n}"),
            ("closed if", "if (x > 1)|", "if (x > 1) {\n  |\n}"),
            (
                "open for",
                "for (let i = 0; i < n; i++|",
                "for (let i = 0; i < n; i++) {\n  |\n}",
            ),
            ("open while", "while (ok|", "while (ok) {\n  |\n}"),
            ("function", "function f(a|", "function f(a) {\n  |\n}"),
            ("class", "class A extends B|", "class A extends B {\n  |\n}"),
            ("else", "if (x) {\n} else|", "if (x) {\n} else {\n  |\n}"),
            (
                "else if",
                "if (x) {\n} else if (y|",
                "if (x) {\n} else if (y) {\n  |\n}",
            ),
            (
                "arrow value",
                "const f = (a) =>|",
                "const f = (a) => {\n  |\n};",
            ),
            (
                "return",
                "function f() {\n  start();\n  return a + b|\n}",
                "function f() {\n  start();\n  return a + b;\n  |\n}",
            ),
            (
                "semicolon-free file",
                "foo(0)\nfoo(1)|",
                "foo(0)\nfoo(1)\n|",
            ),
            ("existing semicolon", "const x = 1;|", "const x = 1;\n|"),
            ("continued call", "foo(a,\n    b|", "foo(a,\n    b);\n|"),
            ("unterminated string", "log(\"a(b|", "log(\"a(b\n|"),
            (
                "line comment",
                "start();\ncall(x) // note|",
                "start();\ncall(x); // note\n|",
            ),
            (
                "existing block",
                "if (a|) {\n  work();\n}",
                "if (a) {\n  |\n  work();\n}",
            ),
            (
                "another call on the next line",
                "foo(a, b|\nbar(c);",
                "foo(a, b);\n|\nbar(c);",
            ),
        ] {
            check(name, "example.ts", before, after, SPACES);
        }
    }

    fn semicolons(source: &str) -> bool {
        let (buffer, tree, _) = parse("example.ts", source);
        uses_semicolons(&tree, &buffer)
    }

    #[test]
    fn semicolon_style_follows_the_file() {
        assert!(semicolons("const a = 1;\nfoo();\nbar()"));
        assert!(!semicolons("const a = 1\nfoo()\nbar();"));
        assert!(!semicolons("for (let i = 0; i < n; i++) {}\nfoo()"));
        check(
            "no-style closer",
            "example.js",
            "start()\nfoo(a|",
            "start()\nfoo(a)\n|",
            SPACES,
        );
    }

    #[test]
    fn a_tie_and_an_empty_file_use_semicolons() {
        assert!(semicolons(""));
        assert!(semicolons("foo();\nbar()"));
    }

    #[test]
    fn only_the_first_two_hundred_statements_are_counted() {
        let before_limit = "foo();\n".repeat(100) + &"bar()\n".repeat(100);
        assert!(semicolons(&(before_limit + &"baz()\n".repeat(101))));
    }

    #[test]
    fn two_carets_in_one_statement_complete_it_once() {
        check(
            "same statement",
            "example.ts",
            "foo(a,|\n  b|",
            "foo(a,\n  b);\n|",
            SPACES,
        );
    }

    #[test]
    fn two_statements_complete_in_one_transaction() {
        check(
            "distinct statements",
            "example.ts",
            "foo(|a);\nbar(|b);",
            "foo(a);\n|\nbar(b);\n|",
            SPACES,
        );
    }

    #[test]
    fn block_indentation_uses_the_document_style() {
        for (indent, inner) in [
            (SPACES, "  "),
            (
                Indent {
                    size: 4,
                    insert_spaces: true,
                },
                "    ",
            ),
            (
                Indent {
                    size: 4,
                    insert_spaces: false,
                },
                "\t",
            ),
        ] {
            check(
                "configured indent",
                "example.ts",
                "if (a)|",
                &format!("if (a) {{\n{inner}|\n}}"),
                indent,
            );
        }
    }

    #[test]
    fn brackets_in_regex_and_template_literals_are_ignored() {
        check(
            "regex and template",
            "example.ts",
            "foo(/[(]/, `[${`{`}`|",
            "foo(/[(]/, `[${`{`}`);\n|",
            SPACES,
        );
    }

    #[test]
    fn an_opener_matched_on_a_later_line_is_not_closed_again() {
        check(
            "later closer",
            "example.ts",
            "foo(\n  a,|\n  b\n);",
            "foo(\n  a,\n  b\n);\n|",
            SPACES,
        );
    }

    #[test]
    fn a_multiline_template_is_completed_after_its_last_row() {
        check(
            "multiline template",
            "example.ts",
            "start();\nconst msg = `first|\nsecond`;\nnext();",
            "start();\nconst msg = `first\nsecond`;\n|\nnext();",
            SPACES,
        );
        check(
            "multiline template with a blank row and trailing comment",
            "example.ts",
            "start();\nconst msg = `first\n  |\nsecond` // note",
            "start();\nconst msg = `first\n  \nsecond`; // note\n|",
            SPACES,
        );
    }

    #[test]
    fn an_unresolved_caret_does_not_cancel_another_statements_completion() {
        check(
            "closing brace and call",
            "example.ts",
            "if (ready) {\n  work();\n}|\nnext()|",
            "if (ready) {\n  work();\n}\n|\nnext();\n|",
            SPACES,
        );
    }

    #[test]
    fn closers_go_before_trailing_whitespace_and_a_line_comment() {
        check(
            "trailing comment",
            "example.js",
            "foo(a, b   // comment|  ",
            "foo(a, b);   // comment  \n|",
            SPACES,
        );
    }

    #[test]
    fn tsx_source_completes_under_the_tsx_grammar() {
        check(
            "tsx",
            "example.tsx",
            "render(<View />|",
            "render(<View />);\n|",
            SPACES,
        );
    }

    #[test]
    fn a_standalone_comment_only_opens_a_new_line() {
        check(
            "standalone comment",
            "example.ts",
            "function f() {\n  // note ([|\n}",
            "function f() {\n  // note ([\n  |\n}",
            SPACES,
        );
        check(
            "block comment",
            "example.ts",
            "  /* note [| */",
            "  /* note [ */\n  |",
            SPACES,
        );
    }

    #[test]
    fn an_open_method_header_gets_a_body() {
        check(
            "method",
            "example.ts",
            "class A {\n  method(x: T|\n}",
            "class A {\n  method(x: T) {\n    |\n  }\n}",
            SPACES,
        );
        check(
            "static async method",
            "example.ts",
            "class A {\n  static async method(x|\n}",
            "class A {\n  static async method(x) {\n    |\n  }\n}",
            SPACES,
        );
        check(
            "exported async function",
            "example.ts",
            "export async function f(a|",
            "export async function f(a) {\n  |\n}",
            SPACES,
        );
        check(
            "exported arrow",
            "example.ts",
            "export const f = (a) =>|",
            "export const f = (a) => {\n  |\n};",
            SPACES,
        );
    }

    #[test]
    fn a_header_with_an_unclosed_body_reuses_its_opening_brace() {
        for (before, after) in [
            ("if (ok) {|", "if (ok) {\n  |\n}"),
            ("class A {|", "class A {\n  |\n}"),
            ("const f = (a) => {|", "const f = (a) => {\n  |\n};"),
        ] {
            check(before, "example.ts", before, after, SPACES);
        }
    }

    #[test]
    fn a_configured_semicolon_rule_overrides_the_file_heuristic() {
        for (before, after, semicolons) in [
            ("start()\nfoo(a|", "start()\nfoo(a);\n|", true),
            ("start();\nfoo(a|", "start();\nfoo(a)\n|", false),
        ] {
            let (source, mut selections) = marked(before);
            let (expected, caret) = marked(after);
            let (mut buffer, tree, language) = parse("example.ts", &source);
            assert_ne!(uses_semicolons(&tree, &buffer), semicolons);
            complete_statements(
                &tree,
                &buffer,
                &selections,
                language,
                SPACES,
                Some(semicolons),
            )
            .unwrap()
            .apply(&mut buffer, &mut selections)
            .unwrap();
            assert_eq!(buffer.to_string(), expected);
            assert_eq!(selections, caret);
        }
    }
}
