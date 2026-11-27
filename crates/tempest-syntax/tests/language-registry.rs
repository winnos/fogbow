use std::collections::HashSet;
use tempest_syntax::{is_json_family, language_for_path, languages};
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
    assert_eq!(languages().len(), 6);
    for language in languages() {
        let query = Query::new(&language.grammar, &language.highlight_query).unwrap();
        assert!(query.capture_names().contains(&"string"), "{}", language.id);
        if !is_json_family(language.id) {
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
    for path in ["file.rs", "file", ".ts", "file.ts.bak", "folder.json/file"] {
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
        if is_json_family(language.id) {
            assert!(language.servers.is_empty());
        } else {
            assert_eq!(language.servers.len(), 1);
            let server = language.servers[0];
            assert_eq!(server.id, "typescript-language-server");
            assert_eq!(server.command, "typescript-language-server");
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
    for path in ["package.json", "a.json", "tsconfig.json.bak", "a.txt"] {
        assert!(comment_tokens_for_path(path, None).is_none(), "{path}");
    }
}
