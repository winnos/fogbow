use std::path::Path;
use tempest_syntax::{SyntaxState, emmet_context, language_for_path};
use tempest_text::Buffer;

fn check(path: &str, marked: &str, head: &str, expected: bool) {
    let start = marked.find('|').unwrap();
    let end = marked.rfind('|').unwrap() - 1;
    let source = marked.replace('|', "");
    let buffer = Buffer::new(&source);
    let syntax = SyntaxState::new(language_for_path(Path::new(path)).unwrap(), &buffer).unwrap();
    let snapshot = syntax.snapshot();
    let range = start..end;
    let allowed = match path {
        "test.html" => emmet_context::html(&snapshot, &buffer, range),
        "test.jsx" | "test.tsx" => emmet_context::jsx(&snapshot, &buffer, range, head),
        _ => emmet_context::css(&snapshot, &buffer, range),
    };
    assert_eq!(
        allowed,
        expected,
        "{marked}\n{}",
        syntax.tree().root_node().to_sexp()
    );
}

#[test]
fn html_requires_text_outside_tags_and_raw_elements() {
    for example in ["|ul>li.item*3|", "<main>|ul>li|</main>"] {
        check("test.html", example, "", true);
    }
    for example in [
        "<|div|>",
        "<p |div|>",
        "<p |div|",
        "<p title=\"|div|\">",
        "<p title=\"|div|",
        "<p title=|div|>",
        "<!-- |div| -->",
        "<!-- |div|",
        "<script>|div|</script>",
        "<script>|div|",
        "<style>|div|</style>",
    ] {
        check("test.html", example, "", false);
    }
}

#[test]
fn css_family_requires_a_declaration_start() {
    for path in ["test.css", "test.scss", "test.less"] {
        for example in [
            ".card { |m10| }",
            ".card { |m10+p20| }",
            ".card {\n color: red;\n |m10|\n}",
            ".card {\n |m10|",
        ] {
            check(path, example, "", true);
        }
        for example in [
            "|m10| {}",
            "@media screen { |m10| }",
            ".card { @media |m10| { .nested {} } }",
            ".card { color: |m10|; }",
            ".card { |m10|: 2px; }",
            ".card { @|m10| }",
            ".card { content: \"|m10|\"; }",
            ".card { /* |m10| */ }",
            ".card { /* |m10|",
        ] {
            check(path, example, "", false);
        }
    }
}

#[test]
fn jsx_requires_children_or_a_whole_expression_at_a_jsx_start() {
    for path in ["test.jsx", "test.tsx"] {
        for example in [
            "|div.foo|",
            "|.foo|",
            "|#foo|",
            "const App = () => (|div.foo|);",
            "const App = () => (|.foo|);",
            "function App() { return (|div.foo|); }",
            "const App = () => (|div.foo|",
            "const App = () => <main>|div.foo|</main>;",
            "const App = () => <main>|#app|</main>;",
            "const App = () => <main>|a|</main>;",
        ] {
            let head = if example.contains("|a|") { "a" } else { "div" };
            check(path, example, head, true);
        }
        for (example, head) in [
            ("const n = |data.length|", "data"),
            ("const n = |title.trim|", "title"),
            ("const n = |items.map|", "items"),
            ("if (|data.length|) {}", "data"),
            ("consume((|div.foo|));", "div"),
            ("|form.reset|", "form"),
            ("const App = () => <main>{|div.foo|}</main>;", "div"),
            ("const App = () => <body title=\"|div.foo|\" />;", "div"),
            ("const n = \"|div.foo|", "div"),
            ("const n = `|div.foo|`", "div"),
            ("const n = `text ${|div.foo|}`", "div"),
            ("// |div.foo|", "div"),
            ("/* |div.foo|", "div"),
            ("import x from \"|div.foo|\";", "div"),
            ("const div = 0; const App = () => (|div.foo|);", "div"),
            ("const {name: div = 0} = props; (|div.foo|);", "div"),
            ("function render({div}) { return (|div.foo|); }", "div"),
            ("import {foo as div} from 'ui'; (|div.foo|);", "div"),
            ("const a = 0; const App = () => <main>|a|</main>;", "a"),
        ] {
            check(path, example, head, false);
        }
    }
}
