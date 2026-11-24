use super::{scan, texts};
use std::path::Path;
use tempest_todo::{Patterns, scan_text};

#[test]
fn todo_in_a_line_comment_is_found() {
    let items = scan("src/a.ts", "\r\nconst n = 0; // café TODO: change n\r\n");
    assert_eq!(texts(&items), ["TODO: change n"]);
    assert_eq!(items[0].path, Path::new("src/a.ts"));
    assert_eq!(items[0].line, 1);
    assert_eq!(items[0].end_line, 1);
    assert_eq!(items[0].column, "const n = 0; // café ".len());
}

#[test]
fn todo_in_a_block_comment_is_found() {
    let items = scan("a.ts", "/* note\n * TODO: old\n */ const id = 0;");
    assert_eq!(texts(&items), ["TODO: old"]);
    assert_eq!((items[0].line, items[0].column), (1, 3));
}

#[test]
fn todo_in_a_string_is_not_found() {
    let source = r#"const a = '// TODO'; const b = "\"/* FIXME */"; // TODO: keep"#;
    assert_eq!(texts(&scan("a.ts", source)), ["TODO: keep"]);
}

#[test]
fn todo_in_a_template_literal_is_not_found() {
    let source = "const a = `literal // TODO\n \\${/* FIXME */} \\` // TODO`; // TODO: keep";
    assert_eq!(texts(&scan("a.ts", source)), ["TODO: keep"]);
}

#[test]
fn comment_inside_a_template_interpolation_is_found() {
    let source = "`// TODO ${ {a: `/* FIXME */ ${1 /* TODO: nested */}`}.a\n\
                  // FIXME: outer interpolation\n} // TODO again`; // TODO: after";
    assert_eq!(
        texts(&scan("a.ts", source)),
        ["TODO: nested", "FIXME: outer interpolation", "TODO: after"]
    );
}

#[test]
fn identifier_todo_list_is_not_found() {
    assert!(scan("a.ts", "const todo = 0; // todo_list TODO2\n").is_empty());
}

#[test]
fn hash_comment_languages_are_scanned() {
    for path in [
        "a.yml",
        "a.yaml",
        "a.toml",
        "a.sh",
        "a.bash",
        "a.zsh",
        "a.env",
        "Dockerfile",
        "Makefile",
        ".env",
        ".env.local",
    ] {
        let items = scan(path, "value = '# TODO'\n# TODO: hash\n// FIXME: slash");
        assert_eq!(texts(&items), ["TODO: hash"], "{path}");
    }
}

#[test]
fn css_has_no_line_comments() {
    let source = "// TODO: slash\na { content: '/* FIXME */'; }\n/* TODO: block */";
    assert_eq!(texts(&scan("a.css", source)), ["TODO: block"]);
    for path in ["a.scss", "a.less"] {
        assert_eq!(texts(&scan(path, source)), ["TODO: slash", "TODO: block"]);
    }
}

#[test]
fn markdown_html_comment_is_found() {
    let source = "Prose '/* TODO */'\n<!-- TODO: update quote -->\n// FIXME: prose";
    for path in ["a.md", "a.mdx"] {
        assert_eq!(texts(&scan(path, source)), ["TODO: update quote"]);
    }
}

#[test]
fn tsconfig_json_is_scanned_and_plain_json_is_not() {
    let source = "{ \"label\": \"// FIXME\",\n // TODO: document\n}";
    for path in [
        "tsconfig.json",
        "tsconfig.app.json",
        "jsconfig.json",
        "a.jsonc",
    ] {
        assert_eq!(texts(&scan(path, source)), ["TODO: document"]);
    }
    assert!(
        scan_text(
            Path::new("package.json"),
            source,
            &Patterns::new(&[]).unwrap()
        )
        .is_none()
    );
}

#[test]
fn unknown_extension_is_unsupported() {
    assert!(scan_text(Path::new("a.rs"), "// TODO", &Patterns::new(&[]).unwrap()).is_none());
}

#[test]
fn hash_apostrophe_in_yaml_prose_keeps_later_comments() {
    let source = "name: It's here\n# TODO: first\nkey: 'v'\n# TODO: second\n";
    assert_eq!(
        texts(&scan("ci.yml", source)),
        ["TODO: first", "TODO: second"]
    );
}

#[test]
fn hash_apostrophe_in_shell_prose_keeps_later_comments() {
    let source = "echo don't\n# TODO: shell\n";
    assert_eq!(texts(&scan("x.sh", source)), ["TODO: shell"]);
}
