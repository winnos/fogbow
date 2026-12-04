use std::path::Path;

use tempest_scopes::{Matcher, parse};
use unicode_normalization::UnicodeNormalization;

fn matcher(pattern: &str) -> Matcher {
    Matcher::new(pattern).unwrap_or_else(|error| panic!("{pattern}: {error}"))
}

fn matching<'a>(pattern: &str, paths: &[&'a str]) -> Vec<&'a str> {
    let matcher = matcher(pattern);
    paths
        .iter()
        .copied()
        .filter(|path| matcher.is_match(Path::new(path)))
        .collect()
}

fn error(pattern: &str) -> String {
    Matcher::new(pattern).map(|_| ()).unwrap_err().to_string()
}

fn nfd(text: &str) -> String {
    let decomposed: String = text.nfd().collect();
    assert_ne!(decomposed, text, "{text} has no decomposed form");
    decomposed
}

#[test]
fn an_empty_or_blank_pattern_is_an_error_at_its_end() {
    assert_eq!(error(""), "Column 1: Expected a pattern");
    assert_eq!(error("   "), "Column 4: Expected a pattern");
    assert_eq!(error("\t"), "Column 2: Expected a pattern");
}

#[test]
fn a_missing_operand_is_an_error_at_the_gap() {
    for (pattern, expected) in [
        ("!", "Column 2: Expected a pattern"),
        ("! ", "Column 3: Expected a pattern"),
        ("src/** ||", "Column 10: Expected a pattern"),
        ("|| src/**", "Column 1: Expected a pattern"),
        ("a && && b", "Column 6: Expected a pattern"),
        ("()", "Column 2: Unexpected ')'"),
        ("(a || )", "Column 7: Unexpected ')'"),
        ("a)", "Column 2: Unexpected ')'"),
    ] {
        assert_eq!(error(pattern), expected, "{pattern:?}");
    }
}

#[test]
fn an_empty_quoted_glob_is_rejected_or_matches_no_file() {
    for (pattern, column) in [(r#""""#, 1), (r#"tiếng.md || """#, 13)] {
        let Err(error) = Matcher::new(pattern) else {
            panic!("an empty glob must be rejected at column {column}");
        };
        assert_eq!(
            error.to_string(),
            format!("Column {column}: Expected a pattern")
        );
    }
}

#[test]
fn a_quoted_glob_with_spaces_follows_the_same_anchoring_rules() {
    let paths = [
        "my docs/a.md",
        "src/my docs/a.md",
        "read me.md",
        "src/read me.md",
        "readme.md",
    ];
    assert_eq!(matching(r#""my docs/**""#, &paths), ["my docs/a.md"]);
    assert_eq!(
        matching(r#""read me.md""#, &paths),
        ["read me.md", "src/read me.md"]
    );
    assert_eq!(
        matching(r#""my docs/" || "read me.md""#, &paths),
        ["my docs/a.md", "read me.md", "src/read me.md"]
    );
}

#[test]
fn operator_characters_inside_quotes_match_literally() {
    let paths = [
        "a && b.ts",
        "src/a && b.ts",
        "a.ts",
        "b.ts",
        "(x).ts",
        "!draft.md",
        "draft.md",
    ];
    assert_eq!(
        matching(r#""a && b.ts""#, &paths),
        ["a && b.ts", "src/a && b.ts"]
    );
    assert_eq!(matching(r#""(x).ts""#, &paths), ["(x).ts"]);
    assert_eq!(matching(r#""!draft.md""#, &paths), ["!draft.md"]);
    assert_eq!(matching("!draft.md && *.md", &paths), ["!draft.md"]);
}

#[test]
fn a_quote_must_be_separated_from_a_bare_glob_by_an_operator() {
    assert_eq!(
        error(r#"src/"my docs""#),
        "Column 5: Expected '&&' or '||' between patterns"
    );
    assert_eq!(error(r#"a || "b"#), "Column 6: Unclosed quote");
}

#[test]
fn nested_negations_cancel_and_negate_whole_groups() {
    let paths = ["src/a.ts", "src/a.md", "lib/b.ts", "README.md"];
    assert_eq!(matching("!!src/**", &paths), ["src/a.ts", "src/a.md"]);
    assert_eq!(matching("! ! ! src/**", &paths), ["lib/b.ts", "README.md"]);
    assert_eq!(matching("!(!src/** || *.md)", &paths), ["src/a.ts"]);
    assert_eq!(
        matching("!(src/** && !*.md) && !lib/**", &paths),
        ["src/a.md", "README.md"]
    );
    assert_eq!(matching(r#"!"src/a.ts" && src/**"#, &paths), ["src/a.md"]);
}

#[test]
fn a_bang_inside_a_glob_is_part_of_the_name() {
    let paths = ["a!b.ts", "src/a!b.ts", "ab.ts"];
    assert_eq!(matching("a!b.ts", &paths), ["a!b.ts", "src/a!b.ts"]);
    assert_eq!(matching("[!a]b.ts", &["ab.ts", "xb.ts"]), ["xb.ts"]);
}

#[test]
fn nesting_up_to_the_limit_parses_and_deeper_is_a_positioned_error() {
    let bangs = |count: usize| format!("{}a.ts", "!".repeat(count));
    let groups = |count: usize| format!("{}a.ts{}", "(".repeat(count), ")".repeat(count));
    assert!(matcher(&bangs(128)).is_match(Path::new("a.ts")));
    assert!(matcher(&groups(128)).is_match(Path::new("a.ts")));
    assert_eq!(
        error(&bangs(129)),
        "Column 130: Pattern is nested too deeply"
    );
    assert_eq!(
        error(&groups(129)),
        "Column 130: Pattern is nested too deeply"
    );
    assert_eq!(
        error(&bangs(100_000)),
        "Column 130: Pattern is nested too deeply"
    );
    assert_eq!(
        error(&"!(".repeat(100_000)),
        "Column 130: Pattern is nested too deeply"
    );
}

#[test]
fn a_long_flat_chain_does_not_count_as_nesting() {
    let names: Vec<_> = (0..2_000).map(|index| format!("f{index}.ts")).collect();
    let matcher = matcher(&names.join(" || "));
    assert!(matcher.is_match(Path::new("src/f1999.ts")));
    assert!(!matcher.is_match(Path::new("src/f2000.ts")));
    assert!(parse(&names.join(" && ")).is_ok());
}

#[test]
fn operators_need_no_surrounding_spaces() {
    let paths = ["src/a.ts", "src/a.md", "docs/b.md", "lib/c.ts"];
    assert_eq!(
        matching("src/**&&!*.md||docs/**", &paths),
        ["src/a.ts", "docs/b.md"]
    );
    assert_eq!(
        matching("(src/**||lib/**)&&*.ts", &paths),
        ["src/a.ts", "lib/c.ts"]
    );
}

#[test]
fn trailing_slashes_mean_everything_under_that_anchored_directory() {
    let paths = [
        "src/lib/a.ts",
        "src/lib/deep/b.ts",
        "lib/c.ts",
        "pkg/node_modules/d.js",
        "node_modules/e.js",
        "docs/f.md",
        "docs/drafts/g.md",
    ];
    assert_eq!(matching("lib/", &paths), ["lib/c.ts"]);
    assert_eq!(
        matching("src/lib/", &paths),
        ["src/lib/a.ts", "src/lib/deep/b.ts"]
    );
    assert_eq!(
        matching(r#""src/lib/""#, &paths),
        ["src/lib/a.ts", "src/lib/deep/b.ts"]
    );
    assert_eq!(matching("node_modules/", &paths), ["node_modules/e.js"]);
    assert_eq!(
        matching("**/node_modules/", &paths),
        ["pkg/node_modules/d.js", "node_modules/e.js"]
    );
    assert_eq!(matching("docs/ && !docs/drafts/", &paths), ["docs/f.md"]);
    assert_eq!(matching("/", &paths), paths);
}

#[test]
fn brace_alternatives_and_question_marks_stay_in_one_segment() {
    let paths = ["a.ts", "a.tsx", "a.js", "src/b.tsx", "ab.ts", "a/b.ts"];
    assert_eq!(
        matching("*.{ts,tsx}", &paths),
        ["a.ts", "a.tsx", "src/b.tsx", "ab.ts", "a/b.ts"]
    );
    assert_eq!(matching("??.ts", &paths), ["ab.ts"]);
    assert_eq!(matching("a?b.ts", &paths), Vec::<&str>::new());
}

#[test]
fn vietnamese_paths_match_in_either_normalization() {
    let folder = "tài-liệu";
    let file = "ghi-chú.md";
    let composed = format!("{folder}/{file}");
    let decomposed = nfd(&composed);
    let paths = [composed.as_str(), decomposed.as_str(), "docs/search.md"];
    for pattern in [
        format!("{folder}/**"),
        nfd(&format!("{folder}/**")),
        file.to_owned(),
        nfd(file),
        format!("\"{folder}/\""),
        format!("\"{}\"", nfd(file)),
        format!("{folder}/ && !docs/**"),
    ] {
        assert_eq!(
            matching(&pattern, &paths),
            [composed.as_str(), decomposed.as_str()],
            "{pattern:?}"
        );
    }
    assert!(matching("Tài-liệu/**", &paths).is_empty());
}

#[test]
fn a_star_matches_composed_and_decomposed_vietnamese_characters() {
    let matcher = matcher("ti*ng.md");
    assert!(matcher.is_match(Path::new("tiếng.md")));
    assert!(matcher.is_match(Path::new(&nfd("tiếng.md"))));
}

#[test]
fn a_question_mark_and_a_class_match_one_vietnamese_character() {
    for (pattern, path) in [
        ("ti?ng.md", "tiếng.md".to_owned()),
        ("ti?ng.md", nfd("tiếng.md")),
        ("t?i.md", "tài.md".to_owned()),
        ("[ếệ]-*.md", "ế-a.md".to_owned()),
        ("[ếệ]-*.md", nfd("ệ-a.md")),
        ("[ế-ệ].md", "docs/ề.md".to_owned()),
        ("docs/**/{?.md,[ếệ].txt}", "docs/deep/ệ.txt".to_owned()),
        ("docs/?-chú.md", "docs/ệ-chú.md".to_owned()),
    ] {
        assert!(
            matcher(pattern).is_match(Path::new(&path)),
            "{pattern} {path}"
        );
    }
    for (pattern, path) in [
        ("?.md", "ếệ.md"),
        ("docs/?é.md", "docs//é.md"),
        ("docs/[!a]é.md", "docs//é.md"),
        ("docs/[/ế]é.md", "docs//é.md"),
        ("[ếệ].md", "e.md"),
        ("[!ế].md", "ế.md"),
        ("docs/?.md", "other/docs/ế.md"),
    ] {
        assert!(
            !matcher(pattern).is_match(Path::new(path)),
            "{pattern} {path}"
        );
    }
}

#[test]
fn unicode_and_ordinary_globs_share_the_wide_match_mask() {
    let ordinary: Vec<_> = (0..64).map(|index| format!("file-{index}.ts")).collect();
    let matcher = matcher(&format!("([ếệ].md || {}) && !?.txt", ordinary.join(" || ")));
    assert!(matcher.is_match(Path::new(&nfd("notes/ệ.md"))));
    assert!(matcher.is_match(Path::new("src/file-63.ts")));
    assert!(!matcher.is_match(Path::new("notes/e.md")));
}

#[test]
fn quoted_vietnamese_columns_count_characters() {
    assert_eq!(
        error(r#""tài liệu/**" x"#),
        "Column 15: Expected '&&' or '||' between patterns"
    );
    assert_eq!(error(r#"tài-liệu/** || "chú"#), "Column 16: Unclosed quote");
    assert_eq!(
        error("(tài-liệu/** || ghi-chú.md"),
        "Column 27: Expected ')' for '(' at column 1"
    );
}

#[test]
fn the_sample_fixture_scope_skips_the_vietnamese_notes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/scopes-sample");
    let file = tempest_scopes::ScopeFile::load(&root).unwrap();
    let scope = file
        .scopes()
        .iter()
        .find(|entry| entry.scope.name == "src không test")
        .unwrap();
    let matcher = scope.matcher.as_ref().unwrap();
    assert!(matcher.is_match(Path::new("src/session/store.ts")));
    assert!(!matcher.is_match(Path::new("src/router.spec.ts")));
    assert!(!matcher.is_match(Path::new("tài-liệu/ghi-chú.md")));
    let docs = file
        .scopes()
        .iter()
        .find(|entry| entry.scope.name == "Docs")
        .unwrap();
    let docs = docs.matcher.as_ref().unwrap();
    assert!(docs.is_match(Path::new(&nfd("tài-liệu/ghi-chú.md"))));
}
