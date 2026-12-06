use std::{collections::HashSet, path::Path};
use tempest_syntax::{
    CommentConfigPaths, JsonDialect, is_json_family, json_dialect, json_needs_probe,
    language_for_path, languages, looks_like_json,
};
use tree_sitter::{Parser, Query};

#[test]
fn language_for_path_maps_all_m1_extensions() {
    for (extension, id, lsp_id) in [
        ("ts", "typescript", "typescript"),
        ("mts", "typescript", "typescript"),
        ("cts", "typescript", "typescript"),
        ("tsx", "tsx", "typescriptreact"),
        ("js", "javascript", "javascript"),
        ("jsx", "javascript", "javascriptreact"),
        ("mjs", "javascript", "javascript"),
        ("cjs", "javascript", "javascript"),
        ("json", "json", "json"),
        ("css", "css", "css"),
        ("scss", "scss", "scss"),
        ("less", "less", "less"),
        ("html", "html", "html"),
        ("htm", "html", "html"),
        ("vue", "vue", "vue"),
        ("svelte", "svelte", "svelte"),
        ("py", "python", "python"),
        ("pyi", "python", "python"),
        ("pyw", "python", "python"),
        ("toml", "toml", "toml"),
        ("yaml", "yaml", "yaml"),
        ("yml", "yaml", "yaml"),
        ("md", "markdown", "markdown"),
        ("markdown", "markdown", "markdown"),
        ("rs", "rust", "rust"),
    ] {
        let language = language_for_path(format!("Dự án thử/source.d.{extension}")).unwrap();
        assert_eq!(language.id, id, "{extension}");
        assert_eq!(language.lsp_language_id, lsp_id, "{extension}");
    }
    let extensions: Vec<_> = languages()
        .iter()
        .flat_map(|language| language.extensions)
        .collect();
    assert_eq!(
        extensions.len(),
        extensions.iter().collect::<HashSet<_>>().len()
    );
}

#[test]
fn every_registered_highlight_query_compiles() {
    assert_eq!(languages().len(), 17);
    for language in languages() {
        let query = Query::new(&language.grammar, &language.highlight_query).unwrap();
        assert!(query.capture_names().contains(&"string"), "{}", language.id);
        if matches!(language.id, "vue" | "svelte") {
            assert!(query.capture_names().contains(&"tag"), "{}", language.id);
            continue;
        }
        if matches!(language.id, "toml" | "yaml" | "markdown") {
            continue;
        }
        if !is_json_family(language.id) && language.id != "html" {
            assert!(
                query.capture_names().contains(&"keyword"),
                "{}",
                language.id
            );
        }
        if language.id == "tsx" || language.id == "javascript" {
            assert!(query.capture_names().contains(&"tag"));
        }
        if language.id == "tsx" || language.id == "typescript" {
            assert!(query.capture_names().contains(&"type"));
        }
    }
}

#[test]
fn unknown_extension_has_no_language() {
    for path in ["file.zig", "file", ".ts", "file.ts.bak", "folder.json/file"] {
        assert!(language_for_path(path).is_none(), "{path}");
    }
}

#[test]
fn registered_grammars_parse_their_languages() {
    for (path, source) in [
        ("a.ts", "const n: number = 1;"),
        ("a.tsx", "const view = <div>{n}</div>;"),
        ("a.jsx", "const view = <div>{n}</div>;"),
        ("a.json", r#"{"enabled":true}"#),
    ] {
        let mut parser = Parser::new();
        parser
            .set_language(&language_for_path(path).unwrap().grammar)
            .unwrap();
        assert!(
            !parser.parse(source, None).unwrap().root_node().has_error(),
            "{path}"
        );
    }
}

#[test]
fn server_definitions_are_plain_lists_and_json_has_no_server() {
    for language in languages() {
        if language.id == "python" {
            assert!(language.servers.is_empty(), "{}", language.id);
            continue;
        }
        if matches!(language.id, "vue" | "svelte" | "rust") {
            assert!(language.servers.is_empty(), "{}", language.id);
            continue;
        }
        if matches!(language.id, "toml" | "yaml" | "markdown") {
            assert!(language.servers.is_empty(), "{}", language.id);
            continue;
        }
        if is_json_family(language.id) {
            assert!(language.servers.is_empty());
        } else {
            assert_eq!(language.servers.len(), 1);
            let server = language.servers[0];
            let expected = match language.id {
                "css" | "scss" | "less" => "vscode-css-language-server",
                "html" => "vscode-html-language-server",
                _ => "typescript-language-server",
            };
            assert_eq!(server.id, expected);
            assert_eq!(server.command, expected);
            assert_eq!(server.args, ["--stdio"]);
        }
    }
}

#[test]
fn comment_tokens_follow_languages_and_only_the_approved_json_paths() {
    use std::path::Path;
    use tempest_syntax::comment_tokens_for_path;
    for path in [
        "a.ts",
        "a.tsx",
        "a.js",
        "a.jsx",
        "tsconfig.json",
        "jsconfig.json",
        "tsconfig.build.json",
        "jsconfig.test.json",
        "x.jsonc",
        "x.json5",
        "nested/.vscode/settings.json",
        ".devcontainer.json",
        ".devcontainer/devcontainer.json",
        ".eslintrc",
        ".eslintrc.json",
        ".babelrc",
        ".tempest/run.json",
        "a.scss",
        "a.less",
        "a.rs",
    ] {
        let tokens = comment_tokens_for_path(path, None).unwrap();
        assert_eq!(
            (tokens.line, tokens.block_open, tokens.block_close),
            ("//", "/*", "*/")
        );
    }
    let directory = Path::new("/config/Tempest");
    let config_paths = tempest_syntax::CommentConfigPaths::new(directory);
    for name in ["settings.json", "keymap.json"] {
        assert!(comment_tokens_for_path(directory.join(name), Some(&config_paths)).is_some());
        assert!(
            comment_tokens_for_path(Path::new("/project").join(name), Some(&config_paths))
                .is_none()
        );
    }
    for path in [
        "package.json",
        "a.json",
        "tsconfig.json.bak",
        "a.txt",
        ".prettierrc",
        ".tempest/http-env.json",
        "a.css",
        "a.html",
        "a.htm",
    ] {
        assert!(comment_tokens_for_path(path, None).is_none(), "{path}");
    }
}

#[test]
fn language_for_path_maps_json_dialect_file_names() {
    for (path, id) in [
        ("a.jsonc", "jsonc"),
        ("a.json5", "json5"),
        ("tsconfig.json", "jsonc"),
        ("jsconfig.app.json", "jsonc"),
        ("nested/.vscode/tasks.json", "jsonc"),
        (".eslintrc", "jsonc"),
        (".babelrc", "json5"),
        (".prettierrc", "json"),
        ("settings.json", "json"),
    ] {
        let language = language_for_path(path);
        assert_eq!(language.map(|language| language.id), Some(id), "{path}");
        let language = language.unwrap();
        assert_eq!(language.lsp_language_id, id, "{path}");
        assert!(is_json_family(language.id));
    }
    assert!(!is_json_family("javascript"));
}

#[test]
fn json_dialect_follows_the_table_and_the_resolved_user_config_paths() {
    use JsonDialect::{Json, Json5, Jsonc};

    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/..");
    let config_paths = CommentConfigPaths::resolve(&directory);
    let canonical = directory.canonicalize().unwrap();
    for (path, dialect) in [
        ("x.json", Json),
        ("x.jsonc", Jsonc),
        ("x.json5", Json5),
        ("src/tsconfig.json", Jsonc),
        ("src/tsconfig.app.test.json", Jsonc),
        ("jsconfig.json", Jsonc),
        ("jsconfig.test.json", Jsonc),
        (".vscode/settings.json", Jsonc),
        (".vscode/nested/settings.json", Json),
        ("node_modules/example/.devcontainer.json", Jsonc),
        (".devcontainer/devcontainer.json", Jsonc),
        ("nested/devcontainer.json", Json),
        (".eslintrc.json", Jsonc),
        (".eslintrc", Jsonc),
        (".tempest/run.json", Jsonc),
        (".tempest/http-env.json", Json),
        (".tempest/data-sources.json", Json),
        (".tempest/.devcontainer.json", Json),
        (".tempest/tsconfig.json", Jsonc),
        (".babelrc", Json5),
        (".prettierrc", Json),
        ("settings.json", Json),
        ("keymap.json", Json),
    ] {
        assert_eq!(
            json_dialect(path, Some(&config_paths)),
            Some(dialect),
            "{path}"
        );
    }
    for name in ["settings.json", "keymap.json"] {
        let path = directory.join(name);
        assert_eq!(json_dialect(&path, None), Some(Json));
        assert_eq!(json_dialect(&path, Some(&config_paths)), Some(Jsonc));
        assert_eq!(
            json_dialect(canonical.join(name), Some(&config_paths)),
            Some(Jsonc)
        );
        assert_eq!(language_for_path(&path).unwrap().id, "json");
    }
    assert_eq!(json_dialect("tsconfig.json.bak", None), None);
    assert_eq!(json_dialect("a.ts", None), None);
}

#[test]
fn extensionless_configs_need_a_probe_and_yaml_is_not_json() {
    for path in ["nested/.eslintrc", ".prettierrc"] {
        assert!(json_needs_probe(path), "{path}");
    }
    for path in [
        ".eslintrc.json",
        ".prettierrc.yaml",
        ".babelrc",
        "package.json",
    ] {
        assert!(!json_needs_probe(path), "{path}");
    }
    for json in [
        "{}",
        "  []",
        "\u{feff} /* lead */ // next\r\n {",
        "// line\u{2028}[]",
    ] {
        assert!(looks_like_json(json), "{json:?}");
    }
    for other in [
        "root: true",
        "---\n[]",
        "# comment\n{}",
        "/* never closed\n{}",
        "// only",
        "/",
    ] {
        assert!(!looks_like_json(other), "{other:?}");
    }
    assert!(tempest_syntax::looks_like_json_chunks([
        "\u{feff}/",
        "* comment *",
        "/\n{"
    ]));
}

#[test]
fn tempest_compiler_configs_allow_comments_but_http_and_data_configs_are_strict() {
    use tempest_syntax::{JsonDialect, json_dialect};

    for name in [
        "tsconfig.json",
        "tsconfig.app.json",
        "jsconfig.json",
        "jsconfig.app.json",
    ] {
        let path = format!("workspace/.tempest/{name}");
        assert_eq!(json_dialect(path, None), Some(JsonDialect::Jsonc), "{name}");
    }
    for name in ["http-env.json", "data-sources.json"] {
        let path = format!("workspace/.tempest/{name}");
        assert_eq!(json_dialect(path, None), Some(JsonDialect::Json), "{name}");
    }
}

#[test]
fn babel_json_config_files_use_json5() {
    use tempest_syntax::{JsonDialect, json_dialect, language_for_path};

    for path in [
        ".babelrc.json",
        "babel.config.json",
        "workspace/.tempest/babel.config.json",
        "workspace/.vscode/.babelrc.json",
    ] {
        assert_eq!(json_dialect(path, None), Some(JsonDialect::Json5), "{path}");
        assert_eq!(language_for_path(path).unwrap().id, "json5", "{path}");
    }
}

#[test]
fn python_has_line_comments_only() {
    for path in ["a.py", "a.pyi", "a.pyw"] {
        let tokens = tempest_syntax::comment_tokens_for_path(path, None).unwrap();
        assert_eq!(
            (tokens.line, tokens.block_open, tokens.block_close),
            ("#", "", ""),
            "{path}"
        );
    }
}

#[test]
fn the_python_query_uses_registered_tokens_for_every_capture() {
    let language = language_for_path("model.py").unwrap();
    let query = Query::new(&language.grammar, &language.highlight_query).unwrap();
    for capture in query.capture_names() {
        assert_eq!(
            tempest_syntax::Token::from_capture(capture).capture(),
            *capture
        );
    }
}

#[test]
fn data_formats_have_their_comment_tokens() {
    for (path, expected) in [
        ("a.toml", ("#", "", "")),
        ("a.yaml", ("#", "", "")),
        ("a.yml", ("#", "", "")),
        ("a.md", ("", "<!--", "-->")),
        ("a.markdown", ("", "<!--", "-->")),
    ] {
        let tokens = tempest_syntax::comment_tokens_for_path(path, None).unwrap();
        assert_eq!(
            (tokens.line, tokens.block_open, tokens.block_close),
            expected,
            "{path}"
        );
    }
}
