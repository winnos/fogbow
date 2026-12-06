use tree_sitter::{Language, Parser, Query};

#[test]
fn grammars_load_in_tree_sitter_0_27() {
    let cases: [(&str, Language, &str, &str); 4] = [
        (
            "typescript",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "const count: number = 1;",
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ),
        (
            "tsx",
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "const view = <div>{count}</div>;",
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ),
        (
            "javascript with JSX",
            tree_sitter_javascript::LANGUAGE.into(),
            "const view = <div>{count}</div>;",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
        ),
        (
            "json",
            tree_sitter_json::LANGUAGE.into(),
            r#"{"count": 1, "enabled": true}"#,
            tree_sitter_json::HIGHLIGHTS_QUERY,
        ),
    ];
    let web_cases = [
        ("sample.css", ".card { color: #6699ff; }"),
        ("sample.scss", "$accent: #6699ff; .card { color: $accent; }"),
        ("sample.less", "@accent: #6699ff; .card { color: @accent; }"),
        ("sample.html", r#"<main class="card">Hello</main>"#),
        ("sample.vue", "<template><main>Hello</main></template>"),
        ("sample.svelte", "<main>Hello</main>"),
        (
            "models.py",
            include_str!("../../../fixtures/python-sample/src/app/models.py"),
        ),
    ]
    .map(|(path, source)| {
        let config = tempest_syntax::language_for_path(path).expect(path);
        (
            config.id,
            config.grammar.clone(),
            source,
            config.highlight_query.as_str(),
        )
    });

    for (name, language, source, highlights) in cases.into_iter().chain(web_cases) {
        eprintln!(
            "{name}: grammar ABI {}, runtime ABI {}..={}",
            language.abi_version(),
            tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            tree_sitter::LANGUAGE_VERSION,
        );
        let mut parser = Parser::new();
        parser.set_language(&language).expect(name);
        let tree = parser.parse(source, None).expect(name);
        assert!(
            !tree.root_node().has_error(),
            "{name}: {}",
            tree.root_node()
        );
        Query::new(&language, highlights).expect(name);
        if name == "javascript with JSX" || name == "tsx" {
            Query::new(&language, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY).expect(name);
        }
    }
}

#[test]
fn new_grammars_load_and_their_queries_compile() {
    let cases: [(&str, Language, &str, &str, &[&str]); 4] = [
        (
            "Python",
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "@trace\ndef run():\n    return 1\n\nclass Model:\n    pass\n",
            &[
                "function_definition",
                "class_definition",
                "decorated_definition",
                "block",
            ],
        ),
        (
            "TOML",
            tree_sitter_toml_ng::LANGUAGE.into(),
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
            "[project]\nactive = true\n[[models]]\nname = \"tempest\"\n",
            &["table", "table_array_element", "pair", "boolean"],
        ),
        (
            "YAML",
            tree_sitter_yaml::LANGUAGE.into(),
            tree_sitter_yaml::HIGHLIGHTS_QUERY,
            "models:\n  - name: tempest\n",
            &["block_mapping_pair", "block_sequence_item"],
        ),
        (
            "Markdown block",
            tree_sitter_md::LANGUAGE.into(),
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
            "# Tempest\n\nModels\n------\n\n```python\nrun()\n```\n",
            &[
                "section",
                "atx_heading",
                "setext_heading",
                "fenced_code_block",
            ],
        ),
    ];

    // Collect independent failures so one grammar does not hide the other outcomes.
    let mut failures = Vec::new();
    for (name, language, highlights, source, kinds) in cases {
        let abi = language.abi_version();
        let mut parser = Parser::new();
        let parsed = parser.set_language(&language).is_ok()
            && parser
                .parse(source, None)
                .is_some_and(|tree| !tree.root_node().has_error());
        let query = Query::new(&language, highlights);
        let missing: Vec<_> = kinds
            .iter()
            .copied()
            .filter(|kind| language.id_for_node_kind(kind, true) == 0)
            .collect();
        println!(
            "P0a {name}: ABI {abi}, sample parsed: {parsed}, highlight query: {}, missing node kinds: {missing:?}",
            query
                .as_ref()
                .map(|_| "compiled".to_owned())
                .unwrap_or_else(|error| error.to_string())
        );
        if !(13..=15).contains(&abi) || !parsed || query.is_err() || !missing.is_empty() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "grammar probe failures: {failures:?}");
}

#[test]
fn registered_data_formats_use_the_verified_grammar_abis() {
    for (path, abi) in [("a.toml", 14), ("a.yaml", 14), ("a.md", 15)] {
        let config = tempest_syntax::language_for_path(path).unwrap();
        assert_eq!(config.grammar.abi_version(), abi, "{path}");
        Query::new(&config.grammar, &config.highlight_query).expect(path);
    }
}
