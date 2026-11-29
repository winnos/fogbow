use std::ops::Range;

use tree_sitter::Node;

use crate::TreeSnapshot;

/// Find the source byte to query for the type of a selection or caret.
pub fn type_probe(tree: &TreeSnapshot, range: Range<usize>) -> Option<usize> {
    let root = tree.0.root_node();
    if range.start > range.end || range.end > root.end_byte() {
        return None;
    }
    if range.is_empty() {
        let byte = range.start;
        if byte < root.end_byte()
            && let Some(node) = root.named_descendant_for_byte_range(byte, byte + 1)
            && let Some(probe) = token_probe(node)
        {
            return Some(probe);
        }

        // A caret can also sit just after a name, even at the end of the file.
        let node = root.named_descendant_for_byte_range(byte.checked_sub(1)?, byte)?;
        if node.end_byte() != byte {
            return None;
        }
        return token_probe(node);
    }

    let mut node = root.named_descendant_for_byte_range(range.start, range.end)?;
    loop {
        node = match node.kind() {
            "member_expression" => {
                let property = node.child_by_field_name("property")?;
                return (!property.is_missing()).then(|| property.start_byte());
            }
            "call_expression" => node.child_by_field_name("function"),
            "new_expression" => node.child_by_field_name("constructor"),
            "parenthesized_expression" => node
                .named_children(&mut node.walk())
                .find(|child| !child.is_extra()),
            _ => return token_probe(node),
        }?;
    }
}

fn token_probe(node: Node<'_>) -> Option<usize> {
    (matches!(
        node.kind(),
        "identifier" | "type_identifier" | "property_identifier" | "this"
    ) && !node.is_missing())
    .then(|| node.start_byte())
}

#[cfg(test)]
mod tests {
    use super::type_probe;
    use crate::{SyntaxState, language_for_path};
    use std::ops::Range;
    use tempest_text::Buffer;

    fn probe(path: &str, source: &str, range: Range<usize>) -> Option<usize> {
        let language = language_for_path(path).unwrap();
        let syntax = SyntaxState::new(language, &Buffer::new(source)).unwrap();
        assert!(!syntax.tree().root_node().has_error(), "{source}");
        type_probe(&syntax.snapshot(), range)
    }

    fn selection(path: &str, source: &str, selected: &str, expected: Option<&str>) {
        let start = source.find(selected).unwrap();
        assert_eq!(
            probe(path, source, start..start + selected.len()),
            expected.map(|name| source.find(name).unwrap()),
            "{selected} in {source}"
        );
    }

    #[test]
    fn caret_inside_an_identifier_probes_its_start() {
        let source = "const số = 1;";
        let start = source.find("số").unwrap();
        let caret = start + 1;
        assert_eq!(probe("test.ts", source, caret..caret), Some(start));
    }

    #[test]
    fn caret_at_the_end_of_an_identifier_probes_its_start() {
        let source = "value;";
        let caret = "value".len();
        assert_eq!(probe("test.ts", source, caret..caret), Some(0));
        assert_eq!(probe("test.ts", "value", caret..caret), Some(0));
    }

    #[test]
    fn caret_inside_this_probes_its_start() {
        let source = "this.name;";
        assert_eq!(probe("test.ts", source, 2..2), Some(0));
    }

    #[test]
    fn selected_member_probes_the_property() {
        selection("test.ts", "obj.property;", "obj.property", Some("property"));
    }

    #[test]
    fn caret_inside_a_property_probes_its_start() {
        let source = "obj.property;";
        assert_eq!(probe("test.ts", source, 6..6), Some(4));
    }

    #[test]
    fn selected_call_probes_the_callee() {
        selection("test.ts", "invoke(42);", "invoke(42)", Some("invoke"));
    }

    #[test]
    fn selected_method_call_probes_the_method() {
        selection("test.ts", "obj.run();", "obj.run()", Some("run"));
    }

    #[test]
    fn selected_optional_call_in_tsx_probes_the_method() {
        selection(
            "test.tsx",
            "const view = <span>{obj?.render?.()}</span>;",
            "obj?.render?.()",
            Some("render"),
        );
    }

    #[test]
    fn selected_new_expression_probes_the_constructor() {
        selection("test.ts", "new Widget();", "new Widget()", Some("Widget"));
    }

    #[test]
    fn selected_parentheses_probe_the_inner_expression() {
        selection("test.ts", "((obj.run()));", "((obj.run()))", Some("run"));
        selection(
            "test.ts",
            "(/* note */ value);",
            "(/* note */ value)",
            Some("value"),
        );
    }

    #[test]
    fn selected_identifier_in_tsx_probes_its_start() {
        selection(
            "test.tsx",
            "const view = <p>{label}</p>;",
            "label",
            Some("label"),
        );
    }

    #[test]
    fn caret_inside_a_type_annotation_probes_the_type_name() {
        let source = "let result: Result;";
        let start = source.find("Result").unwrap();
        assert_eq!(probe("test.ts", source, start + 1..start + 1), Some(start));
    }

    #[test]
    fn selected_binary_expression_has_no_probe() {
        selection("test.ts", "left + right;", "left + right", None);
    }

    #[test]
    fn literal_expressions_have_no_probe() {
        for literal in ["42", "'words'", "`template ${value}`"] {
            let source = format!("const value = {literal};");
            selection("test.ts", &source, literal, None);
        }
    }

    #[test]
    fn caret_in_whitespace_has_no_probe() {
        assert_eq!(probe("test.ts", "(  value);", 1..1), None);
    }

    #[test]
    fn caret_on_an_operator_has_no_probe() {
        assert_eq!(probe("test.ts", "left + right;", 5..5), None);
        assert_eq!(probe("test.ts", "obj ?.property;", 4..4), None);
    }

    #[test]
    fn a_range_outside_the_tree_has_no_probe() {
        assert_eq!(probe("test.ts", "value", 0..6), None);
        assert_eq!(probe("test.ts", "value", 6..6), None);
        let (start, end) = (4, 2);
        assert_eq!(probe("test.ts", "value", start..end), None);
    }
}
