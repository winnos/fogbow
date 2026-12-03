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
