//! Complete a JavaScript or TypeScript statement using the current syntax tree.

use std::collections::{BTreeMap, HashMap};

use tempest_text::{Buffer, Change, Selection, SelectionSet, Transaction};
use tree_sitter::{Node, TreeCursor};

use crate::TreeSnapshot;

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

/// Return one insertion transaction for the selection set. The last caret in
/// each statement supplies the line to complete.
pub fn complete_statements(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    selections: &SelectionSet,
    language: &str,
    _indent: Indent,
) -> Option<Transaction> {
    if !matches!(language, "javascript" | "typescript" | "tsx") || selections.selections.is_empty()
    {
        return None;
    }
    let root = tree.0.root_node();
    let semicolons = uses_semicolons(tree, buffer);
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
        let first = line.start + leading(&line.text).len();
        let statement = if first < line.code_end && !line.comment_only {
            let probe = head.clamp(first, line.code_end - 1);
            Some(statement_at(root, probe)?)
        } else {
            None
        };
        if let Some(node) = statement
            && let Some(&position) = completed.get(&node.id())
        {
            positions[index] = position;
            continue;
        }
        let completion = if let Some(node) = statement {
            complete_line(buffer, node, &line, semicolons)?
        } else {
            Completion::below(line.end(), leading(&line.text))
        };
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
        start,
        text,
        code_end,
        comment_only,
    })
}

fn statement_at(root: Node<'_>, byte: usize) -> Option<Node<'_>> {
    let mut node = root.descendant_for_byte_range(byte, byte + 1)?;
    loop {
        if takes_semicolon(node) || (node.is_error() && recovery_statement(node)) {
            return Some(node);
        }
        node = node.parent()?;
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
}

fn complete_line(
    buffer: &Buffer,
    node: Node<'_>,
    line: &Line,
    semicolons: bool,
) -> Option<Completion> {
    let statement_line = buffer.line(node.start_position().row)?.to_string();
    let mut completion = Completion::below(line.end(), leading(&statement_line));
    let end = line.code_end.min(node.end_byte());
    let scan = scan_tokens(node, end);
    if scan.open_literal {
        return Some(completion);
    }
    if !takes_semicolon(node) && !(node.is_error() && recovered_statement(&scan)) {
        return None;
    }
    let mut suffix: String = scan.closers.iter().rev().copied().collect();
    if semicolons && (!suffix.is_empty() || node.end_byte() <= line.end()) && scan.last != ";" {
        suffix.push(';');
    }
    if !suffix.is_empty() {
        completion.suffix = Some((end, suffix));
    }
    Some(completion)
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
        let tx = complete_statements(&tree, &buffer, &selections, language, indent)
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
            "foo(\n  a,\n|\n  b\n);",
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

}
