use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, structure::ancestor_ranges};
use tempest_text::Buffer;

fn tree(source: &str) -> TreeSnapshot {
    SyntaxState::new(language_for_path("a.tsx").unwrap(), &Buffer::new(source))
        .unwrap()
        .snapshot()
}

#[test]
fn ancestor_ranges_of_an_argument_grow_to_the_program() {
    assert_eq!(
        ancestor_ranges(&tree("f(a);\n"), 2..3),
        vec![2..3, 1..4, 0..4, 0..5, 0..6]
    );
}
#[test]
fn ancestors_with_the_same_range_are_listed_once() {
    assert_eq!(ancestor_ranges(&tree("name"), 1..1), vec![0..4]);
}

#[test]
fn bracket_queries_use_the_nearest_pair_and_exclude_literal_contents() {
    let source = "function f() { g(a[0]); }";
    let snapshot = tree(source);
    let p = source.find("[0]").unwrap();
    assert_eq!(
        tempest_syntax::structure::bracket_pair(&snapshot, p, false),
        Some(p..p + 3)
    );
    let start = source.find('{').unwrap();
    assert_eq!(
        tempest_syntax::structure::bracket_pair(&snapshot, p, true),
        Some(start..source.len())
    );
    for source in ["const s = '(x)';", "const s = /([x])/;", "// (x)\n"] {
        let p = source.find('x').unwrap();
        assert!(tempest_syntax::structure::bracket_pair(&tree(source), p, false).is_none());
    }
}

#[test]
fn jsx_children_are_distinct_from_attributes_and_expression_code() {
    let source = "const v = <div title='hello'>\n  <span/>\n  text\n  {fn(value)}\n</div>;";
    let snapshot = tree(source);
    for needle in ["<span", "text", "{fn"] {
        assert!(
            tempest_syntax::structure::among_jsx_children(&snapshot, source.find(needle).unwrap()),
            "{needle}"
        );
    }
    for needle in ["title", "hello", "value"] {
        assert!(
            !tempest_syntax::structure::among_jsx_children(&snapshot, source.find(needle).unwrap()),
            "{needle}"
        );
    }
}

#[test]
fn indentation_queries_count_containers_and_skip_multiline_literals() {
    let source = "function f() {\n if (x) {\n y();\n }\n}\n";
    let buffer = Buffer::new(source);
    let snapshot = tree(source);
    let levels: Vec<_> = (0..5)
        .map(|row| {
            tempest_syntax::structure::indentation_level(&snapshot, &buffer, row, "typescript")
        })
        .collect();
    assert_eq!(levels, vec![Some(0), Some(1), Some(2), Some(1), Some(0)]);
    for source in ["const s = `hello\n   world\n`;", "/* hello\n   world\n*/"] {
        assert_eq!(
            tempest_syntax::structure::indentation_level(
                &tree(source),
                &Buffer::new(source),
                1,
                "typescript"
            ),
            None
        );
    }
}

#[test]
fn json_dialects_fold_objects_and_arrays() {
    let source = "{\n  \"items\": [\n    1\n  ]\n}";
    let buffer = Buffer::new(source);
    for id in ["json", "jsonc", "json5"] {
        let language = language_for_path(format!("a.{id}")).unwrap();
        let snapshot = SyntaxState::new(language, &buffer).unwrap().snapshot();
        let candidates = tempest_syntax::fold_candidates_all(&snapshot, &buffer, id);
        let open = source.find('[').unwrap();
        let close = source.find(']').unwrap();
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.start..candidate.end)
                .collect::<Vec<_>>(),
            [0..source.len(), open..close + 1],
            "{id}",
        );
        assert_eq!(
            tempest_syntax::structure::bracket_pair(&snapshot, open, false),
            Some(open..close + 1),
        );
        assert_eq!(
            tempest_syntax::structure::indentation_level(&snapshot, &buffer, 2, id),
            Some(2),
        );
    }
}

#[test]
fn the_enclosing_pair_skips_an_adjacent_sibling_and_stops_at_the_outermost() {
    use tempest_syntax::structure::enclosing_bracket_pair;

    for (source, inner, outer, braces_only) in [
        ("{ {a}{b} }", "{b}", "{ {a}{b} }", true),
        (
            "function f(){ function g(){ } }",
            "{ }",
            "{ function g(){ } }",
            true,
        ),
        ("const v = `${g((a))}`;", "(a)", "((a))", false),
        ("{ f([{a: 1}]); }", "{a: 1}", "{ f([{a: 1}]); }", true),
        ("{ f([{a: 1}]); }", "{a: 1}", "[{a: 1}]", false),
    ] {
        let inner_start = source.find(inner).unwrap();
        let outer_start = source.find(outer).unwrap();
        assert_eq!(
            enclosing_bracket_pair(
                &tree(source),
                inner_start..inner_start + inner.len(),
                braces_only,
            ),
            Some(outer_start..outer_start + outer.len()),
            "{source}"
        );
    }
    assert_eq!(
        enclosing_bracket_pair(&tree("{ {a}{b} }"), 0..10, true),
        None
    );
}

#[test]
fn bracket_search_from_inside_literals_and_comments_finds_the_real_pair() {
    use tempest_syntax::structure::bracket_pair;

    for value in ["\"a[b]c\"", "`a[b]c`", "/* a[b]c */ 1", "// a[b]c\n1"] {
        let source = format!("function f() {{ call({value}); }}");
        let snapshot = tree(&source);
        let caret = source.find("[b]").unwrap() + 1;
        let brace = source.find('{').unwrap();
        let call = source.find("call(").unwrap() + "call".len();
        let end = source.rfind(')').unwrap() + 1;
        assert_eq!(
            bracket_pair(&snapshot, caret, true),
            Some(brace..source.len()),
            "{value}"
        );
        assert_eq!(
            bracket_pair(&snapshot, caret, false),
            Some(call..end),
            "{value}"
        );
    }
}

fn python_tree(buffer: &Buffer) -> TreeSnapshot {
    SyntaxState::new(language_for_path("model.py").unwrap(), buffer)
        .unwrap()
        .snapshot()
}

#[test]
fn python_definitions_and_blocks_fold_through_their_last_row() {
    let buffer = Buffer::new(
        "def train():\n    if enabled:\n        steps = [\n            1,\n            2,\n        ]\n        return steps\n    return []\n\nnext_batch = []\n",
    );
    let candidates = tempest_syntax::fold_candidates_all(&python_tree(&buffer), &buffer, "python");
    let rows: Vec<_> = candidates
        .iter()
        .map(|candidate| candidate.hidden_rows(&buffer).unwrap())
        .collect();
    assert_eq!(rows, [(0, 7), (1, 6), (2, 5)]);
}

#[test]
fn a_decorated_definition_folds_from_its_def_line() {
    let buffer = Buffer::new("@trace\ndef train():\n    return 1\n");
    let tree = python_tree(&buffer);
    let candidates = tempest_syntax::fold_candidates_all(&tree, &buffer, "python");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].start, buffer.line_to_byte(1));
    assert_eq!(candidates[0].hidden_rows(&buffer), Some((1, 2)));
    assert_eq!(
        tempest_syntax::structure::fold_at(&tree, &buffer, "python", buffer.line_to_byte(1)),
        Some(candidates[0].clone())
    );
}

#[test]
fn a_one_line_body_does_not_fold() {
    let buffer = Buffer::new("def train(): return 1\n# region Later\nvalue = 1\n# endregion\n");
    assert!(
        tempest_syntax::fold_candidates_all(&python_tree(&buffer), &buffer, "python").is_empty()
    );
}

#[test]
fn reindent_leaves_python_rows_alone() {
    let buffer = Buffer::new("def train():\n    if enabled:\n        return 1\n");
    let tree = python_tree(&buffer);
    for row in 0..3 {
        assert_eq!(
            tempest_syntax::structure::indentation_level(&tree, &buffer, row, "python"),
            None
        );
    }
}

fn format_folds(path: &str, source: &str) -> Vec<(usize, usize)> {
    let buffer = Buffer::new(source);
    let language = language_for_path(path).unwrap();
    let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
    tempest_syntax::fold_candidates_all(&tree, &buffer, language.id)
        .iter()
        .map(|candidate| candidate.hidden_rows(&buffer).unwrap())
        .collect()
}

#[test]
fn toml_tables_fold() {
    assert_eq!(
        format_folds(
            "a.toml",
            "[project]\nname = 'test'\n[[models]]\nactive = true\n"
        ),
        [(0, 1), (2, 3)]
    );
}

#[test]
fn yaml_mappings_and_sequences_fold() {
    assert_eq!(
        format_folds(
            "a.yaml",
            "options:\n  - name: first\n    active: true\n  - name: second\n"
        ),
        [(0, 3), (1, 2)]
    );
}

#[test]
fn markdown_sections_and_fences_fold() {
    assert_eq!(
        format_folds("a.md", "# Models\n\n```py\nrun()\n```\n\n## Other\ntext\n"),
        [(0, 7), (2, 4), (6, 7)]
    );
}

#[test]
fn reindent_leaves_yaml_toml_and_markdown_rows_alone() {
    for (path, source) in [
        ("a.yaml", "models:\n  name: test\n"),
        ("a.toml", "models = [\n  1,\n]\n"),
        ("a.md", "- models\n  - test\n"),
    ] {
        let buffer = Buffer::new(source);
        let language = language_for_path(path).unwrap();
        let tree = SyntaxState::new(language, &buffer).unwrap().snapshot();
        assert_eq!(
            tempest_syntax::structure::indentation_level(&tree, &buffer, 1, language.id),
            None,
            "{path}"
        );
    }
}
