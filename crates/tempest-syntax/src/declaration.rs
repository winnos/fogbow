use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{Highlighter, LanguageConfig, Span, TreeSnapshot};

pub const MAX_ROWS: usize = 1_000;

pub struct Peek {
    pub rows: Range<usize>,
    pub name: Option<Range<usize>>,
    pub spans: Vec<Span>,
}

/// Find the declaration at a definition byte in the matching buffer snapshot.
pub fn peek(
    tree: Option<&TreeSnapshot>,
    language: Option<&LanguageConfig>,
    buffer: &Buffer,
    byte: usize,
    max_rows: usize,
    context_rows: usize,
) -> Peek {
    let target_row = buffer.byte_to_line(byte);
    let max_rows = max_rows.clamp(1, MAX_ROWS);
    let node = tree.filter(|_| byte < buffer.len_bytes()).and_then(|tree| {
        tree.0
            .root_node()
            .named_descendant_for_byte_range(byte, byte + 1)
    });
    let name = node
        .filter(|node| {
            matches!(
                node.kind(),
                "identifier"
                    | "type_identifier"
                    | "property_identifier"
                    | "private_property_identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            )
        })
        .map(|node| node.byte_range());
    let mut spans = Vec::new();
    let rows = if let (Some(_), Some(_), Some(declaration)) =
        (tree, language, node.and_then(enclosing_declaration))
    {
        let start = preceding_jsdoc(declaration, buffer)
            .unwrap_or(declaration)
            .start_byte();
        let end = declaration.end_byte().saturating_sub(1);
        capped(
            buffer.byte_to_line(start)..buffer.byte_to_line(end) + 1,
            target_row,
            max_rows,
        )
    } else {
        capped(
            target_row.saturating_sub(context_rows)
                ..target_row
                    .saturating_add(context_rows)
                    .saturating_add(1)
                    .min(buffer.line_count()),
            target_row,
            max_rows,
        )
    };
    // The fallback window is coloured from the same tree as a declaration.
    if let (Some(tree), Some(language)) = (tree, language)
        && let Ok(mut highlighter) = Highlighter::new(language)
    {
        spans = highlighter.spans(
            &tree.0,
            buffer,
            buffer.line_to_byte(rows.start)..buffer.line_to_byte(rows.end),
        );
    }
    Peek { rows, name, spans }
}

fn capped(rows: Range<usize>, target: usize, max_rows: usize) -> Range<usize> {
    if rows.len() <= max_rows {
        return rows;
    }
    let start = if target < rows.start + max_rows {
        rows.start
    } else {
        target
            .saturating_sub(max_rows / 2)
            .clamp(rows.start, rows.end - max_rows)
    };
    start..start + max_rows
}

fn enclosing_declaration(mut node: Node<'_>) -> Option<Node<'_>> {
    loop {
        if matches!(
            node.kind(),
            "function_declaration"
                | "generator_function_declaration"
                | "function_signature"
                | "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
                | "enum_declaration"
                | "method_definition"
                | "method_signature"
                | "abstract_method_signature"
                | "field_definition"
                | "public_field_definition"
                | "property_signature"
                | "lexical_declaration"
                | "variable_declaration"
        ) {
            while let Some(parent) = node.parent()
                && matches!(parent.kind(), "export_statement" | "ambient_declaration")
            {
                node = parent;
            }
            return Some(node);
        }
        node = node.parent()?;
    }
}

pub(crate) fn preceding_jsdoc<'tree>(node: Node<'tree>, buffer: &Buffer) -> Option<Node<'tree>> {
    let comment = node.prev_named_sibling()?;
    let start = comment.start_byte();
    if comment.kind() == "comment"
        && comment.end_byte() >= start + 3
        && comment.end_position().row + 1 >= node.start_position().row
        && buffer
            .slice(start..start + 3)
            .is_ok_and(|prefix| prefix.to_string() == "/**")
        && buffer
            .chunks(comment.end_byte()..node.start_byte())
            .is_ok_and(|mut gap| gap.all(|chunk| chunk.trim().is_empty()))
    {
        Some(comment)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, Token, language_for_path};

    fn excerpt(path: &str, source: &str, name: &str) -> Peek {
        let buffer = Buffer::new(source);
        let language = language_for_path(path).unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{source}");
        peek(
            Some(&syntax.snapshot()),
            Some(language),
            &buffer,
            source.find(name).unwrap(),
            MAX_ROWS,
            1,
        )
    }

    #[test]
    fn function_includes_its_adjacent_jsdoc() {
        let source = "const other = 1;\n/** Summary.\n * Details. */\nexport function greet() {\n    return 1;\n}\ngreet();";
        let result = excerpt("sample.ts", source, "greet");
        assert_eq!(result.rows, 1..6);
        assert!(result.spans.iter().any(|span| span.token == Token::Comment));
    }

    #[test]
    fn function_excludes_a_plain_comment() {
        let source = "// Description\nfunction greet() {\n    return 1;\n}";
        assert_eq!(excerpt("sample.js", source, "greet").rows, 1..4);
    }

    #[test]
    fn empty_line_breaks_jsdoc_adjacency() {
        let source = "/** Detached */\n\nfunction greet() {}";
        assert_eq!(excerpt("sample.ts", source, "greet").rows, 2..3);
    }

    #[test]
    fn method_uses_its_own_extent_inside_a_class() {
        let source =
            "class Example {\n  /** Method. */\n  greet() {\n    return 1;\n  }\n  other() {}\n}";
        assert_eq!(excerpt("sample.ts", source, "greet").rows, 1..5);
    }

    #[test]
    fn class_uses_its_whole_body() {
        let source = "// Class\nclass Example {\n  greet() {}\n}\nnew Example();";
        assert_eq!(excerpt("sample.ts", source, "Example").rows, 1..4);
    }

    #[test]
    fn abstract_class_uses_its_whole_body() {
        let source = "abstract class Example {\n  abstract greet(): void;\n}\n";
        assert_eq!(excerpt("sample.ts", source, "Example").rows, 0..3);
        assert_eq!(excerpt("sample.ts", source, "greet").rows, 1..2);
    }

    #[test]
    fn interface_and_its_members_have_separate_extents() {
        let source =
            "interface Example {\n  name: string;\n  greet(\n    name: string\n  ): void;\n}\n";
        assert_eq!(excerpt("sample.ts", source, "Example").rows, 0..6);
        assert_eq!(excerpt("sample.ts", source, "name").rows, 1..2);
        assert_eq!(excerpt("sample.ts", source, "greet").rows, 2..5);
    }

    #[test]
    fn type_alias_includes_the_whole_statement() {
        let source = "type Result =\n  | string\n  | number;\nlet value: Result;";
        assert_eq!(excerpt("sample.ts", source, "Result").rows, 0..3);
    }

    #[test]
    fn enum_uses_its_whole_body() {
        let source = "enum Colour {\n  Green,\n  Blue,\n}\nColour.Green;";
        assert_eq!(excerpt("sample.ts", source, "Colour").rows, 0..4);
    }

    #[test]
    fn arrow_target_includes_the_whole_lexical_declaration() {
        let source =
            "const first = 1,\n  calculate = () => {\n    return first;\n  };\ncalculate();";
        assert_eq!(excerpt("sample.ts", source, "calculate").rows, 0..4);
    }

    #[test]
    fn generator_var_and_field_have_declaration_extents() {
        let source = "function* letters() {\n  yield 'a';\n}\nvar message =\n  'hello';\nclass Example {\n  #field =\n    123;\n}\n";
        assert_eq!(excerpt("sample.js", source, "letters").rows, 0..3);
        assert_eq!(excerpt("sample.js", source, "message").rows, 3..5);
        let field = excerpt("sample.js", source, "#field");
        assert_eq!(field.rows, 6..8);
        let start = source.find("#field").unwrap();
        assert_eq!(field.name, Some(start..start + "#field".len()));
    }

    #[test]
    fn ambient_function_in_a_declaration_file_includes_its_jsdoc() {
        let source = "/** Greets a user. */\ndeclare function greet(\n  name: string\n): void;\ndeclare const other: string;";
        assert_eq!(excerpt("sample.d.ts", source, "greet").rows, 0..4);
    }

    #[test]
    fn target_outside_a_declaration_gets_coloured_context() {
        let source = "first();\nsecond();\ngreet();\nfourth();\nfifth();";
        let result = excerpt("sample.ts", source, "greet");
        assert_eq!(result.rows, 1..4);
        let second = source.find("second").unwrap();
        let fifth = source.find("fifth").unwrap();
        assert!(result.spans.iter().any(|span| span.range.start == second));
        assert!(
            result
                .spans
                .iter()
                .all(|span| second <= span.range.start && span.range.end < fifth)
        );
        let start = source.find("greet").unwrap();
        assert_eq!(result.name, Some(start..start + 5));
    }

    #[test]
    fn large_declaration_cap_keeps_the_target_in_the_window() {
        let source = format!("class Example {{\n{}}}\n", "  // padding\n".repeat(3_000));
        let buffer = Buffer::new(&source);
        let language = language_for_path("sample.ts").unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let byte = source.find('}').unwrap();
        let result = peek(
            Some(&syntax.snapshot()),
            Some(language),
            &buffer,
            byte,
            12,
            1,
        );
        assert_eq!(result.rows.len(), 12);
        assert!(result.rows.contains(&buffer.byte_to_line(byte)));
    }

    #[test]
    fn extent_uses_the_named_row_limit_even_with_a_larger_request() {
        let source = format!("class Example {{\n{}}}\n", "  field = 0;\n".repeat(1_001));
        let buffer = Buffer::new(&source);
        let language = language_for_path("sample.ts").unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let result = peek(
            Some(&syntax.snapshot()),
            Some(language),
            &buffer,
            source.find("Example").unwrap(),
            usize::MAX,
            1,
        );
        assert_eq!(result.rows, 0..1_000);
    }

    #[test]
    fn spans_are_clipped_to_excerpt_rows() {
        let source = "const earlier = 0;\n/** Comment */\nfunction greet() {\n  return 'hi';\n}\nconst later = 1;";
        let buffer = Buffer::new(source);
        let result = excerpt("sample.ts", source, "greet");
        let start = buffer.line_to_byte(result.rows.start);
        let end = buffer.line_to_byte(result.rows.end);
        assert_eq!(result.rows, 1..5);
        assert!(result.spans.iter().any(|span| span.token == Token::String));
        assert!(
            result
                .spans
                .iter()
                .all(|span| span.range.start >= start && span.range.end <= end)
        );
    }

    #[test]
    fn name_is_the_full_identifier_at_the_byte() {
        let source = "function số() {}";
        let buffer = Buffer::new(source);
        let language = language_for_path("sample.ts").unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let start = source.find("số").unwrap();
        let result = peek(
            Some(&syntax.snapshot()),
            Some(language),
            &buffer,
            start + 1,
            MAX_ROWS,
            1,
        );
        assert_eq!(result.name, Some(start..start + "số".len()));
    }

    #[test]
    fn name_in_a_shorthand_binding_is_an_identifier() {
        let source = "const { value } = source;";
        let start = source.find("value").unwrap();
        let result = excerpt("sample.ts", source, "value");
        assert_eq!(result.name, Some(start..start + "value".len()));
    }

    #[test]
    fn missing_tree_or_language_uses_uncoloured_context() {
        let source = "function greet() {\n  first();\n  second();\n  third();\n}\n";
        let buffer = Buffer::new(source);
        let language = language_for_path("sample.ts").unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap().snapshot();
        for (tree, language) in [(None, Some(language)), (Some(&syntax), None)] {
            let result = peek(
                tree,
                language,
                &buffer,
                source.find("second").unwrap(),
                10,
                1,
            );
            assert_eq!(result.rows, 1..4);
            assert!(result.spans.is_empty());
        }
    }

    #[test]
    fn fallback_clamps_at_eof_and_in_an_empty_buffer() {
        let buffer = Buffer::new("first\nlast\n");
        let result = peek(None, None, &buffer, usize::MAX, 10, 1);
        assert_eq!(result.rows, 1..3);
        assert_eq!(result.name, None);
        assert_eq!(peek(None, None, &Buffer::new(""), 0, 10, 8).rows, 0..1);
    }
}
