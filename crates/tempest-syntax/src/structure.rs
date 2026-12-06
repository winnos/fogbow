//! Structural queries expose byte ranges, keeping parser types out of callers.
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::{Node, TreeCursor};

use crate::{TreeSnapshot, is_json_family, regions};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoldCandidate {
    pub start: usize,
    pub end: usize,
    pub closer: Option<Range<usize>>,
    pub group: bool,
}

impl FoldCandidate {
    /// The header stays visible. Return it and the last row that can be hidden.
    pub fn hidden_rows(&self, buffer: &Buffer) -> Option<(usize, usize)> {
        if self.start >= self.end || self.end > buffer.len_bytes() {
            return None;
        }
        let header = buffer.byte_to_line(self.start);
        let end_row = buffer.byte_to_line(self.end - 1);
        if header == end_row {
            return None;
        }
        let hide_end = self.group
            || self.closer.as_ref().is_some_and(|token| {
                !token.is_empty()
                    && token.end <= self.end
                    && buffer.byte_to_line(token.start) == end_row
                    && buffer.byte_to_line(token.end - 1) == end_row
                    && buffer
                        .chunks(token.end..buffer.line_to_byte(end_row + 1))
                        .is_ok_and(|tail| tail.flat_map(str::chars).all(char::is_whitespace))
            });
        let last = end_row - usize::from(!hide_end);
        (last > header).then_some((header, last))
    }
}

fn eligible(candidate: &FoldCandidate, buffer: &Buffer) -> bool {
    candidate.hidden_rows(buffer).is_some()
}

/// Pick the outermost eligible candidate starting on the given buffer row.
pub fn eligible_row_candidate(
    buffer: &Buffer,
    row: usize,
    candidates: impl IntoIterator<Item = FoldCandidate>,
) -> Option<FoldCandidate> {
    candidates
        .into_iter()
        .filter(|candidate| {
            buffer.byte_to_line(candidate.start) == row && eligible(candidate, buffer)
        })
        .max_by_key(|candidate| (candidate.end, std::cmp::Reverse(candidate.start)))
}

enum FoldKinds {
    Script,
    Json,
    Python,
    Toml,
    Yaml,
    Markdown,
    Rust,
}

impl FoldKinds {
    fn for_language(language: &str) -> Option<Self> {
        match language {
            "typescript" | "tsx" | "javascript" => Some(Self::Script),
            id if is_json_family(id) => Some(Self::Json),
            "python" => Some(Self::Python),
            "toml" => Some(Self::Toml),
            "yaml" => Some(Self::Yaml),
            "markdown" => Some(Self::Markdown),
            "rust" => Some(Self::Rust),
            _ => None,
        }
    }

    fn closer(&self, kind: &str) -> Option<&'static str> {
        if matches!(self, Self::Rust) {
            return match kind {
                "block"
                | "declaration_list"
                | "field_declaration_list"
                | "enum_variant_list"
                | "match_block"
                | "use_list" => Some("}"),
                "parameters" | "arguments" => Some(")"),
                "block_comment" => Some("*/"),
                _ => None,
            };
        }
        match kind {
            "object" => Some("}"),
            "array" => Some("]"),
            _ if matches!(self, Self::Json) => None,
            "statement_block" | "class_body" | "object_pattern" | "object_type"
            | "interface_body" | "enum_body" | "switch_body" | "named_imports" => Some("}"),
            "array_pattern" => Some("]"),
            "arguments" | "formal_parameters" => Some(")"),
            "template_string" => Some("`"),
            "comment" => Some("*/"),
            "jsx_element" => Some("jsx_closing_element"),
            "jsx_self_closing_element" => Some("/>"),
            _ => None,
        }
    }
}

fn node_candidate(kinds: &FoldKinds, node: Node<'_>, buffer: &Buffer) -> Option<FoldCandidate> {
    let closerless = match kinds {
        FoldKinds::Python => matches!(
            node.kind(),
            "function_definition"
                | "class_definition"
                | "if_statement"
                | "elif_clause"
                | "else_clause"
                | "for_statement"
                | "while_statement"
                | "with_statement"
                | "try_statement"
                | "except_clause"
                | "finally_clause"
                | "match_statement"
                | "case_clause"
                | "list"
                | "tuple"
                | "set"
                | "dictionary"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
                | "string"
        ),
        FoldKinds::Toml => matches!(node.kind(), "table" | "table_array_element"),
        FoldKinds::Yaml => matches!(node.kind(), "block_mapping_pair" | "block_sequence_item"),
        FoldKinds::Markdown => matches!(node.kind(), "section" | "fenced_code_block"),
        FoldKinds::Script | FoldKinds::Json | FoldKinds::Rust => {
            return delimited_candidate(kinds, node, buffer);
        }
    };
    (closerless && node.start_position().row < node.end_position().row).then(|| FoldCandidate {
        start: node.start_byte(),
        end: node.end_byte(),
        closer: None,
        group: true,
    })
}

fn delimited_candidate(
    kinds: &FoldKinds,
    node: Node<'_>,
    buffer: &Buffer,
) -> Option<FoldCandidate> {
    let token = kinds.closer(node.kind());
    let rust_token_tree = matches!(kinds, FoldKinds::Rust) && node.kind() == "token_tree";
    if (token.is_none() && !rust_token_tree) || node.start_position().row == node.end_position().row
    {
        return None;
    }
    let closer = if let Some(token @ "*/") = token {
        let end = node.end_byte();
        let range = end - 2..end;
        buffer
            .chunks(range.clone())
            .is_ok_and(|text| text.flat_map(str::bytes).eq(token.bytes()))
            .then_some(range)
    } else {
        let mut child = node.walk();
        if child.goto_last_child() {
            while child.node().is_extra() && child.goto_previous_sibling() {}
            let child = child.node();
            let matches_token = token == Some(child.kind())
                || (rust_token_tree && matches!(child.kind(), "}" | ")" | "]"));
            (matches_token && !child.is_missing() && !child.byte_range().is_empty())
                .then(|| child.byte_range())
        } else {
            None
        }
    };
    Some(FoldCandidate {
        start: node.start_byte(),
        end: node.end_byte(),
        closer,
        group: false,
    })
}

#[cfg(test)]
thread_local! {
    static FOLD_NODE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn visit_node() {
    #[cfg(test)]
    FOLD_NODE_VISITS.with(|visits| visits.set(visits.get() + 1));
}

fn import_run(cursor: &TreeCursor<'_>) -> Option<FoldCandidate> {
    let mut backward = cursor.clone();
    let mut forward = cursor.clone();
    let mut start = cursor.node().start_byte();
    let mut end = cursor.node().end_byte();
    let first = start;
    let last = end;
    while backward.goto_previous_sibling() {
        visit_node();
        if backward.node().kind() != "import_statement" {
            break;
        }
        start = backward.node().start_byte();
    }
    while forward.goto_next_sibling() {
        visit_node();
        if forward.node().kind() != "import_statement" {
            break;
        }
        end = forward.node().end_byte();
    }
    (start != first || end != last).then_some(FoldCandidate {
        start,
        end,
        closer: None,
        group: true,
    })
}

/// Find the consecutive import run containing the byte, including later imports.
pub fn import_group_at(tree: &TreeSnapshot, byte: usize) -> Option<FoldCandidate> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte)?;
    loop {
        visit_node();
        let parent = node.parent()?;
        if node.kind() == "import_statement" {
            let mut cursor = parent.walk();
            cursor.goto_first_child_for_byte(node.start_byte())?;
            return (cursor.node() == node)
                .then(|| import_run(&cursor))
                .flatten();
        }
        node = parent;
    }
}

/// The header owns its outermost candidate. In the body, prefer the import
/// group or the innermost eligible enclosing node, then look for a region.
pub fn fold_at(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
    byte: usize,
) -> Option<FoldCandidate> {
    let kinds = FoldKinds::for_language(language)?;
    let row = buffer.byte_to_line(byte);
    let start = buffer.line_to_byte(row);
    let line = buffer.line(row)?.to_string();
    let tail = line
        .trim_end()
        .char_indices()
        .next_back()
        .map_or(start, |(offset, _)| start + offset);
    let ancestors = |byte| {
        let mut node = tree
            .0
            .root_node()
            .named_descendant_for_byte_range(byte, byte);
        std::iter::from_fn(move || {
            let current = node?;
            visit_node();
            node = current.parent();
            Some(current)
        })
    };
    let group = import_group_at(tree, byte).or_else(|| import_group_at(tree, tail));
    let group = group.filter(|_| matches!(kinds, FoldKinds::Script));
    let regions = regions::candidates(tree, buffer, language);
    let first_on_row = regions.partition_point(|candidate| candidate.start < start);
    let next_row = buffer.line_to_byte(row + 1);
    eligible_row_candidate(
        buffer,
        row,
        ancestors(byte)
            .chain(ancestors(tail))
            .filter_map(|node| node_candidate(&kinds, node, buffer))
            .chain(group.iter().cloned())
            .chain(
                regions[first_on_row..]
                    .iter()
                    .take_while(|candidate| candidate.start < next_row)
                    .cloned(),
            ),
    )
    .or_else(|| group.filter(|group| group.start <= byte && byte < group.end))
    .or_else(|| {
        ancestors(byte)
            .filter_map(|node| node_candidate(&kinds, node, buffer))
            .find(|candidate| byte < candidate.end && eligible(candidate, buffer))
    })
    .or_else(|| {
        regions[..first_on_row]
            .iter()
            .rev()
            .find(|candidate| byte < candidate.end && eligible(candidate, buffer))
            .cloned()
    })
}

/// Candidates whose header rows intersect the supplied full-row windows.
pub fn fold_candidates(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
    rows: &[Range<usize>],
) -> Vec<FoldCandidate> {
    one_per_header(
        buffer,
        fold_candidates_in_windows(tree, buffer, language, rows),
    )
}

/// Distinct candidates in the requested header windows, including nested
/// candidates sharing a header. Validation matches their derived fold ranges.
pub fn fold_candidates_in_windows(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
    rows: &[Range<usize>],
) -> Vec<FoldCandidate> {
    let mut windows: Vec<_> = rows
        .iter()
        .filter(|range| !range.is_empty())
        .cloned()
        .collect();
    windows.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for window in windows {
        if let Some(last) = merged.last_mut()
            && window.start <= last.end
        {
            last.end = last.end.max(window.end);
        } else {
            merged.push(window);
        }
    }
    candidates(tree, buffer, language, Some(&merged))
}

/// Candidates in document order for a whole-file fold request.
pub fn fold_candidates_all(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
) -> Vec<FoldCandidate> {
    one_per_header(buffer, candidates(tree, buffer, language, None))
}

fn candidates(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
    windows: Option<&[Range<usize>]>,
) -> Vec<FoldCandidate> {
    let Some(kinds) = FoldKinds::for_language(language) else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    walk_candidates(tree.0.root_node(), buffer, &kinds, windows, &mut raw);
    let count = raw.len();
    raw.extend(
        regions::candidates(tree, buffer, language)
            .iter()
            .filter(|candidate| header_in_windows(buffer, candidate.start, windows))
            .cloned(),
    );
    if raw.len() != count {
        raw.sort_by_key(|candidate| candidate.start);
    }
    raw
}

fn one_per_header(buffer: &Buffer, raw: Vec<FoldCandidate>) -> Vec<FoldCandidate> {
    let mut raw = raw.into_iter().peekable();
    let mut result = Vec::new();
    while let Some(first) = raw.next() {
        let row = buffer.byte_to_line(first.start);
        let row_end = buffer.line_to_byte(row + 1);
        let same_row = std::iter::from_fn(|| raw.next_if(|candidate| candidate.start < row_end));
        result.extend(eligible_row_candidate(
            buffer,
            row,
            std::iter::once(first).chain(same_row),
        ));
    }
    result
}

fn header_in_windows(buffer: &Buffer, start: usize, windows: Option<&[Range<usize>]>) -> bool {
    windows.is_none_or(|windows| {
        let row = buffer.byte_to_line(start);
        windows
            .get(windows.partition_point(|window| window.end <= buffer.line_to_byte(row)))
            .is_some_and(|window| window.start < buffer.line_to_byte(row + 1))
    })
}

struct CandidateChildren<'tree, 'windows> {
    cursor: TreeCursor<'tree>,
    windows: Option<&'windows [Range<usize>]>,
    import_end: usize,
    advance: bool,
}

impl<'tree, 'windows> CandidateChildren<'tree, 'windows> {
    fn new(node: Node<'tree>, windows: Option<&'windows [Range<usize>]>) -> Option<Self> {
        let mut cursor = node.walk();
        let windows = if let Some(windows) = windows {
            let windows =
                &windows[windows.partition_point(|window| window.end <= node.start_byte())..];
            cursor.goto_first_child_for_byte(windows.first()?.start)?;
            Some(windows)
        } else if cursor.goto_first_child() {
            None
        } else {
            return None;
        };
        Some(Self {
            cursor,
            windows,
            import_end: 0,
            advance: false,
        })
    }

    fn next(
        &mut self,
        buffer: &Buffer,
        kinds: &FoldKinds,
        result: &mut Vec<FoldCandidate>,
    ) -> Option<Node<'tree>> {
        if self.advance && !self.cursor.goto_next_sibling() {
            return None;
        }
        self.advance = true;
        if let Some(mut windows) = self.windows {
            loop {
                let node = self.cursor.node();
                windows =
                    &windows[windows.partition_point(|window| window.end <= node.start_byte())..];
                let window = windows.first()?;
                if node.end_byte() > window.start {
                    break;
                }
                self.cursor.goto_parent();
                self.cursor.goto_first_child_for_byte(window.start)?;
            }
            self.windows = Some(windows);
        }
        let node = self.cursor.node();
        if matches!(kinds, FoldKinds::Script)
            && node.start_byte() >= self.import_end
            && node.kind() == "import_statement"
            && let Some(group) = import_run(&self.cursor)
        {
            self.import_end = group.end;
            if header_in_windows(buffer, group.start, self.windows) {
                result.push(group);
            }
        }
        Some(node)
    }
}

fn walk_candidates(
    mut node: Node<'_>,
    buffer: &Buffer,
    kinds: &FoldKinds,
    mut windows: Option<&[Range<usize>]>,
    result: &mut Vec<FoldCandidate>,
) {
    let mut stack = Vec::new();
    loop {
        visit_node();
        if header_in_windows(buffer, node.start_byte(), windows)
            && let Some(candidate) = node_candidate(kinds, node, buffer)
        {
            result.push(candidate);
        }
        if let Some(children) = CandidateChildren::new(node, windows) {
            stack.push(children);
        }
        loop {
            let Some(children) = stack.last_mut() else {
                return;
            };
            if let Some(child) = children.next(buffer, kinds, result) {
                node = child;
                windows = children.windows;
                break;
            }
            stack.pop();
        }
    }
}

pub fn ancestor_ranges(tree: &TreeSnapshot, range: Range<usize>) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(range.start, range.end);
    while let Some(current) = node {
        let bytes = current.byte_range();
        if result.last() != Some(&bytes) {
            result.push(bytes);
        }
        node = current.parent();
    }
    result
}

/// A pair consists of the opener's byte and one byte past the closer.
/// Tokens in strings, comments and regex literals never become bracket pairs.
pub fn bracket_pair(tree: &TreeSnapshot, byte: usize, braces_only: bool) -> Option<Range<usize>> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if matches!(
            current.kind(),
            "string" | "template_string" | "comment" | "regex"
        ) {
            node = current.parent();
            continue;
        }
        for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
            if braces_only && open != "{" {
                continue;
            }
            let mut cursor = current.walk();
            let opener = current
                .children(&mut cursor)
                .find(|child| child.kind() == open);
            let mut cursor = current.walk();
            let closer = current
                .children(&mut cursor)
                .find(|child| child.kind() == close);
            if let (Some(opener), Some(closer)) = (opener, closer)
                && opener.start_byte() <= byte
                && byte <= closer.end_byte()
            {
                return Some(opener.start_byte()..closer.end_byte());
            }
        }
        node = current.parent();
    }
    None
}

/// Finds the closest bracket pair that strictly contains an already matched pair.
pub fn enclosing_bracket_pair(
    tree: &TreeSnapshot,
    inner: Range<usize>,
    braces_only: bool,
) -> Option<Range<usize>> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(inner.start, inner.end);
    while let Some(current) = node {
        for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
            if braces_only && open != "{" {
                continue;
            }
            let mut cursor = current.walk();
            let opener = current.children(&mut cursor).find(|child| {
                child.kind() == open && !child.is_missing() && child.start_byte() < inner.start
            });
            let mut cursor = current.walk();
            let closer = current.children(&mut cursor).find(|child| {
                child.kind() == close && !child.is_missing() && child.end_byte() > inner.end
            });
            if let (Some(opener), Some(closer)) = (opener, closer) {
                return Some(opener.start_byte()..closer.end_byte());
            }
        }
        node = current.parent();
    }
    None
}

/// True at text or a child element/expression boundary, not within attributes
/// or JavaScript embedded in an expression container.
pub fn among_jsx_children(tree: &TreeSnapshot, byte: usize) -> bool {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if matches!(current.kind(), "jsx_attribute" | "jsx_closing_element")
            || (matches!(
                current.kind(),
                "jsx_opening_element" | "jsx_self_closing_element" | "jsx_expression"
            ) && byte > current.start_byte())
        {
            return false;
        }
        let Some(parent) = current.parent() else {
            return false;
        };
        if matches!(parent.kind(), "jsx_element" | "jsx_fragment")
            && !matches!(
                current.kind(),
                "jsx_opening_element" | "jsx_closing_element"
            )
        {
            return true;
        }
        node = Some(parent);
    }
    false
}

/// Project-owned indentation kinds. Counts depend on structure, not existing
/// whitespace; a closing delimiter uses the indentation of its opener's line.
pub fn indentation_level(
    tree: &TreeSnapshot,
    buffer: &tempest_text::Buffer,
    row: usize,
    language: &str,
) -> Option<usize> {
    if matches!(language, "python" | "toml" | "yaml" | "markdown") {
        return None;
    }
    let line = buffer.line(row)?.to_string();
    let body = line.trim_start_matches([' ', '\t']);
    let byte = buffer.line_to_byte(row) + line.len() - body.len();
    if body.starts_with([')', ']', '}'])
        && let Some(pair) = bracket_pair(tree, byte, false)
        && pair.end - 1 == byte
    {
        let opener_row = buffer.byte_to_line(pair.start);
        if opener_row < row {
            return indentation_level(tree, buffer, opener_row, language);
        }
    }
    let kinds: &[&str] = match language {
        id if is_json_family(id) => &["object", "array"],
        "typescript" | "tsx" => &[
            "statement_block",
            "class_body",
            "object",
            "object_pattern",
            "array",
            "array_pattern",
            "arguments",
            "formal_parameters",
            "switch_body",
            "enum_body",
            "interface_body",
            "object_type",
            "type_arguments",
            "type_parameters",
            "jsx_element",
            "jsx_fragment",
            "jsx_expression",
        ],
        "javascript" => &[
            "statement_block",
            "class_body",
            "object",
            "object_pattern",
            "array",
            "array_pattern",
            "arguments",
            "formal_parameters",
            "switch_body",
            "jsx_element",
            "jsx_fragment",
            "jsx_expression",
        ],
        _ => &[],
    };
    let mut level = 0;
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte);
    while let Some(current) = node {
        if current.kind() == "template_string"
            || (current.kind() == "comment"
                && buffer
                    .slice(current.start_byte()..current.end_byte())
                    .is_ok_and(|text| text.chunks().flat_map(str::bytes).take(2).eq([b'/', b'*'])))
        {
            return None;
        }
        if current.kind() == "jsx_closing_element"
            && body.starts_with("</")
            && let Some(element) = current.parent()
        {
            let opener_row = element.start_position().row;
            if opener_row < row {
                return indentation_level(tree, buffer, opener_row, language);
            }
        }
        if current.start_position().row < row && kinds.contains(&current.kind()) {
            level += 1;
        }
        node = current.parent();
    }
    Some(level)
}

#[cfg(test)]
mod fold_tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};

    fn parse(path: &str, source: &str) -> (TreeSnapshot, Buffer, &'static str) {
        let language = language_for_path(path).unwrap();
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        (tree, buffer, language.id)
    }

    fn all(path: &str, source: &str) -> Vec<FoldCandidate> {
        let (tree, buffer, language) = parse(path, source);
        fold_candidates_all(&tree, &buffer, language)
    }

    fn windows(buffer: &Buffer, rows: Range<usize>) -> Vec<Range<usize>> {
        std::iter::once(buffer.line_to_byte(rows.start)..buffer.line_to_byte(rows.end)).collect()
    }

    fn deep_json_fold_discovery(windowed: bool) {
        let depth = 80_000;
        let source = format!("{}0\n{}", "[\n".repeat(depth), "]\n".repeat(depth));
        let (tree, buffer, language) = parse("deep.json", &source);
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let candidates = if windowed {
                    fold_candidates_in_windows(
                        &tree,
                        &buffer,
                        language,
                        &windows(&buffer, 0..depth),
                    )
                } else {
                    fold_candidates_all(&tree, &buffer, language)
                };
                assert_eq!(candidates.len(), depth);
                assert!(candidates.iter().enumerate().all(|(row, candidate)| {
                    candidate.hidden_rows(&buffer) == Some((row, 2 * depth - row))
                }));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn whole_tree_fold_discovery_handles_deep_json() {
        deep_json_fold_discovery(false);
    }

    #[test]
    fn windowed_fold_discovery_handles_deep_json() {
        deep_json_fold_discovery(true);
    }

    #[test]
    fn fold_candidates_cover_blocks_objects_classes_and_switches() {
        let source = "function f() {\n  f();\n}\nconst obj = {\n  a: 1\n}\nclass C {\n  a = 1\n}\nswitch (x) {\n  default: break;\n}";
        let starts = all("a.ts", source)
            .into_iter()
            .map(|c| c.start)
            .collect::<Vec<_>>();
        let expected = source
            .match_indices("{")
            .map(|(start, _)| start)
            .collect::<Vec<_>>();
        assert_eq!(starts, expected);
    }

    #[test]
    fn jsx_elements_fold_in_tsx_and_jsx() {
        let source = "const x = <div>\n  x\n</div>\nconst y = <img\n  src=\"x\"\n/>";
        for path in ["a.tsx", "a.jsx"] {
            let candidates = all(path, source);
            assert_eq!(candidates.len(), 2);
            assert_eq!(candidates[0].start, source.find("<div>").unwrap());
            assert_eq!(candidates[1].start, source.find("<img").unwrap());
        }
    }

    const IMPORTS: &str =
        "import a from \"a\";\nimport b from \"b\";\nimport c from \"c\";\nconst d = 0;";

    #[test]
    fn consecutive_imports_form_one_group_without_a_closer() {
        assert_eq!(
            all("a.ts", IMPORTS),
            vec![FoldCandidate {
                start: 0,
                end: IMPORTS.rfind("\n").unwrap(),
                closer: None,
                group: true
            }]
        );
    }

    #[test]
    fn import_group_is_found_from_any_import_in_the_run() {
        let (tree, buffer, language) = parse("a.ts", IMPORTS);
        let group = fold_candidates_all(&tree, &buffer, language).pop().unwrap();
        for (start, _) in IMPORTS.match_indices("from") {
            assert_eq!(import_group_at(&tree, start + 5), Some(group.clone()));
        }
        assert_eq!(import_group_at(&tree, IMPORTS.find("const").unwrap()), None);
    }

    #[test]
    fn a_multi_row_first_import_heads_the_group() {
        let source = "import {\n a,\n b\n} from \"a\";\nimport c from \"c\";";
        let (tree, buffer, language) = parse("a.ts", source);
        let candidates = fold_candidates(&tree, &buffer, language, &windows(&buffer, 0..1));
        assert_eq!(
            candidates,
            vec![FoldCandidate {
                start: 0,
                end: source.len(),
                closer: None,
                group: true
            }]
        );
        assert!(fold_candidates(&tree, &buffer, language, &windows(&buffer, 4..5)).is_empty());
    }

    #[test]
    fn multi_line_comments_fold_and_single_line_ones_do_not() {
        let source = "// line\n/* single */\n/**\n * doc\n */";
        let candidates = all("a.ts", source);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].start, source.find("/**").unwrap());
    }

    #[test]
    fn rust_folds_multiline_nodes_with_their_actual_closers() {
        for (source, opener, closer) in [
            ("fn run() {\n    step();\n}\n", "{", "}"),
            ("impl Item {\n    fn run() {}\n}\n", "{", "}"),
            ("struct Item {\n    field: u8,\n}\n", "{", "}"),
            ("enum Item {\n    First,\n    Second,\n}\n", "{", "}"),
            (
                "fn run() {\n    match x {\n        _ => (),\n    }\n}\n",
                "{\n        _",
                "}",
            ),
            ("use items::{\n    self,\n    Item,\n};\n", "{", "}"),
            ("fn run(\n    x: u8,\n) {}\n", "(\n", ")"),
            ("fn run() {\n    step(\n        1,\n    );\n}\n", "(\n", ")"),
            ("make! {\n    Item\n}\n", "{", "}"),
            ("make!(\n    Item\n);\n", "(", ")"),
            (
                "make![\n    Item // keep this with the macro\n];\n",
                "[",
                "]",
            ),
            ("/*\n    comment\n*/\n", "/*", "*/"),
        ] {
            let start = source.find(opener).unwrap();
            let candidate = all("lib.rs", source)
                .into_iter()
                .find(|candidate| candidate.start == start)
                .unwrap_or_else(|| panic!("missing Rust fold for {source:?}"));
            let range = candidate.closer.unwrap();
            assert_eq!(range.end, candidate.end, "{source}");
            assert_eq!(&source[range], closer, "{source}");
        }
    }

    #[test]
    fn rust_single_line_nodes_do_not_fold() {
        let source = "fn run() { step(1); }\nuse items::{Item};\nmake![Item];\n/* comment */";
        assert!(all("lib.rs", source).is_empty());
    }

    #[test]
    fn json_objects_and_arrays_fold() {
        let source = "{\n  \"a\": [\n    1\n  ]\n}";
        let candidates = all("a.json", source);
        assert_eq!(
            candidates.iter().map(|c| c.start).collect::<Vec<_>>(),
            [0, source.find("[").unwrap()]
        );
    }

    #[test]
    fn single_row_nodes_are_not_candidates() {
        assert!(all("a.ts", "function f(a) { return [a]; }\nconst x = { a: 1 };").is_empty());
    }

    #[test]
    fn the_outermost_candidate_owns_a_shared_header_row() {
        let source = "const o = { a: {\n  b: 1\n},\n  c: 2\n}";
        let candidates = all("a.ts", source);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].start, source.find("{").unwrap());
        assert_eq!(candidates[0].end, source.len());
    }

    #[test]
    fn a_body_caret_folds_the_innermost_eligible_node_on_a_shared_header() {
        let source = "const o = { a: {\n  b: 1\n},\n  c: 2\n}";
        let buffer = Buffer::new(source);
        let language = crate::language_for_path("a.ts").unwrap();
        let tree = crate::SyntaxState::new(language, &buffer)
            .unwrap()
            .snapshot();
        let candidate = fold_at(&tree, &buffer, language.id, source.find("b:").unwrap()).unwrap();
        assert_eq!(candidate.start, source.rfind('{').unwrap());
        let close = source.find('}').unwrap();
        assert_eq!(candidate.closer, Some(close..close + 1));
        assert_eq!(candidate.hidden_rows(&buffer), Some((0, 1)));
    }

    #[test]
    fn closer_is_the_grammar_closing_token() {
        for (source, closer) in [
            ("function f() {\n  f();\n  f(); }", "}"),
            ("const a = [\n  1,\n  2 ]", "]"),
            ("f(\n  1,\n  2 )", ")"),
            ("const a = `one\n  two\n  three`", "`"),
            ("/* one\n two\n three */", "*/"),
            ("const x = <div>\n x\n y</div>", "</div>"),
            ("const x = <img\n src=\"x\"\n alt=\"y\" />", "/>"),
        ] {
            let candidates = all("a.tsx", source);
            let start = source.rfind(closer).unwrap();
            assert_eq!(
                candidates[0].closer,
                Some(start..start + closer.len()),
                "{source}"
            );
        }
    }

    #[test]
    fn missing_closing_token_has_no_closer() {
        let source = "{\n  \"a\": 1,\n  \"b\": 2";
        let candidates = all("a.json", source);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].closer, None);
    }

    #[test]
    fn trailing_tokens_after_the_closer_are_not_part_of_it() {
        let source = "call({\n  a: 1\n  });";
        let (tree, buffer, _) = parse("a.ts", source);
        let mut node = tree
            .0
            .root_node()
            .descendant_for_byte_range(source.find("{").unwrap(), source.find("{").unwrap() + 1)
            .unwrap();
        while node.kind() != "object" {
            node = node.parent().unwrap();
        }
        let candidate = node_candidate(&FoldKinds::Script, node, &buffer).unwrap();
        let start = source.find("});").unwrap();
        assert_eq!(candidate.closer, Some(start..start + 1));
        assert_eq!(candidate.hidden_rows(&buffer), Some((0, 1)));
    }

    #[test]
    fn header_windows_find_a_candidate_on_a_long_scrolled_header() {
        let source = format!("function f() {{{}\n  f();\n}}", " ".repeat(40_000));
        let (tree, buffer, language) = parse("a.ts", &source);
        let candidates = fold_candidates(&tree, &buffer, language, &windows(&buffer, 0..1));
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].start, source.find("{").unwrap());
    }

    #[test]
    fn candidates_outside_the_header_windows_are_not_returned() {
        let source = "function f() {\n  const x = [\n    1\n  ]\n}\nfunction g() {\n  g();\n}";
        let (tree, buffer, language) = parse("a.ts", source);
        let candidates = fold_candidates(&tree, &buffer, language, &windows(&buffer, 1..2));
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].start, source.find("[").unwrap());
    }

    #[test]
    fn candidates_are_deduplicated_across_windows() {
        let (tree, buffer, language) = parse("a.ts", "function f() {\n f();\n}");
        let window = windows(&buffer, 0..1).pop().unwrap();
        assert_eq!(
            fold_candidates(&tree, &buffer, language, &[window.clone(), window]).len(),
            1
        );
    }

    #[test]
    fn unknown_language_has_no_candidates() {
        let (tree, buffer, _) = parse("a.ts", "function f() {\n f();\n}");
        assert!(fold_candidates(&tree, &buffer, "unknown", &windows(&buffer, 0..1)).is_empty());
        assert!(fold_candidates_all(&tree, &buffer, "unknown").is_empty());
    }

    fn check_visits(tree: &TreeSnapshot, buffer: &Buffer, rows: Range<usize>) {
        fn depth(mut node: Node<'_>) -> usize {
            let mut cursor = node.walk();
            let mut max = 1;
            if cursor.goto_first_child() {
                loop {
                    node = cursor.node();
                    max = max.max(1 + depth(node));
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
            max
        }
        let bound = 64 * (rows.len() + depth(tree.0.root_node()));
        FOLD_NODE_VISITS.set(0);
        let candidates = fold_candidates(tree, buffer, "typescript", &windows(buffer, rows));
        let visits = FOLD_NODE_VISITS.get();
        println!("candidate traversal: {visits} visits (bound {bound})");
        assert!(visits <= bound, "{visits} > {bound}");
        assert!(!candidates.is_empty());
    }

    #[test]
    fn candidate_walk_visits_a_bounded_number_of_nodes() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/large/TypeScript/src/compiler/checker.ts"
        );
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped: checker.ts fixture absent");
                return;
            }
            Err(error) => panic!("{error}"),
        };
        let (tree, buffer, _) = parse("a.ts", &source);
        check_visits(&tree, &buffer, 26_000..26_060);
    }

    #[test]
    fn wide_sibling_runs_are_skipped_without_visiting_each_sibling() {
        use std::fmt::Write;
        let mut source = "const obj = {\n".to_owned();
        for i in 0..5_000 {
            writeln!(source, "  p{i}: [\n    {i}\n  ],").unwrap();
        }
        source.push_str("}");
        let (tree, buffer, _) = parse("a.ts", &source);
        check_visits(&tree, &buffer, 14_941..15_001);
    }

    #[test]
    fn fold_candidates_all_is_sorted_and_matches_the_windowed_walk() {
        let source = "import a from \"a\";\nimport b from \"b\";\nfunction f() {\n const x = {\n  a: 1\n }\n}\n";
        let (tree, buffer, language) = parse("a.ts", source);
        let all = fold_candidates_all(&tree, &buffer, language);
        assert_eq!(all.len(), 3);
        assert!(all.windows(2).all(|pair| pair[0].start < pair[1].start));
        assert_eq!(
            all,
            fold_candidates(
                &tree,
                &buffer,
                language,
                &windows(&buffer, 0..buffer.line_count())
            )
        );
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailwindContext {
    Other,
    ClassAttribute,
    Stylesheet,
}

/// Classify a Tailwind trigger at the byte of the just-inserted character.
pub fn tailwind_trigger_context(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
    css: bool,
    class_attributes: &[&str],
) -> TailwindContext {
    let root = tree.0.root_node();
    let Some(mut node) = root.descendant_for_byte_range(byte, byte.saturating_add(1)) else {
        return TailwindContext::Other;
    };
    let mut in_value = false;
    loop {
        match node.kind() {
            "comment" | "template_substitution" => return TailwindContext::Other,
            "string" | "template_string" | "attribute_value" | "quoted_attribute_value" => {
                in_value = true;
            }
            "attribute" | "jsx_attribute" => {
                let is_html = node.kind() == "attribute";
                return if in_value
                    && let Some(name) = node.named_child(0)
                    && buffer.slice(name.byte_range()).is_ok_and(|name| {
                        let name = name.to_string();
                        class_attributes.iter().any(|attribute| {
                            if is_html {
                                name.eq_ignore_ascii_case(attribute)
                            } else {
                                name == *attribute
                            }
                        })
                    }) {
                    TailwindContext::ClassAttribute
                } else {
                    TailwindContext::Other
                };
            }
            "block" if css => return TailwindContext::Stylesheet,
            _ => {}
        }
        let Some(parent) = node.parent() else {
            return TailwindContext::Other;
        };
        node = parent;
    }
}
