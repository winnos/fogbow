use std::path::Path;
use tempest_syntax::{format_symbols::outline, web_symbols::Symbol};

fn symbols(path: &str, source: &str) -> Vec<Symbol> {
    let (symbols, truncated) = outline(Path::new(path), source);
    assert!(!truncated);
    symbols
}

fn rows(symbols: &[Symbol]) -> Vec<(&str, u16)> {
    symbols
        .iter()
        .map(|symbol| (symbol.name.as_str(), symbol.depth))
        .collect()
}

#[test]
fn toml_tables_are_roots_with_their_keys() {
    let source = "global = 1\n[project]\nname = 'sample'\n[tool.ruff]\nline-length = 88\n";
    let result = symbols("pyproject.toml", source);
    assert_eq!(
        rows(&result),
        [
            ("global", 0),
            ("[project]", 0),
            ("name", 1),
            ("[tool.ruff]", 0),
            ("line-length", 1)
        ]
    );
    assert_eq!(&source[result[3].selection.clone()], "[tool.ruff]");
    assert!(result[3].range.contains(&result[4].selection.start));
    assert!(!result[1].range.contains(&result[3].selection.start));
}

#[test]
fn toml_array_tables_repeat_as_roots() {
    let source = "[[model]]\nname = 'first'\n[[model]]\nname = 'second'\n";
    let result = symbols("app.toml", source);
    assert_eq!(
        rows(&result),
        [("[[model]]", 0), ("name", 1), ("[[model]]", 0), ("name", 1)]
    );
    assert!(result[2].range.contains(&result[3].selection.start));
    assert!(!result[0].range.contains(&result[2].selection.start));
}

#[test]
fn yaml_keys_nest_by_depth() {
    let source = "training:\n  dataset:\n    name: sample\n  output: {path: runs}\n";
    let result = symbols("config.yaml", source);
    assert_eq!(
        rows(&result),
        [
            ("training", 0),
            ("dataset", 1),
            ("name", 2),
            ("output", 1),
            ("path", 2)
        ]
    );
    assert!(!result[1].range.contains(&result[3].selection.start));
}

#[test]
fn a_yaml_sequence_item_is_labelled_by_its_first_pair() {
    let source = "pipeline:\n  - name: normalize\n    enabled: true\n  - name: report\n";
    let result = symbols("config.yml", source);
    assert_eq!(
        rows(&result),
        [
            ("pipeline", 0),
            ("name: normalize", 1),
            ("name", 2),
            ("enabled", 2),
            ("name: report", 1),
            ("name", 2),
        ]
    );
    assert_eq!(&source[result[1].selection.clone()], "name: normalize");
}

#[test]
fn yaml_documents_are_separate_roots() {
    let source = "training: true\n---\nevaluation: true\n";
    let result = symbols("config.yaml", source);
    assert_eq!(
        rows(&result),
        [
            ("Document 1", 0),
            ("training", 1),
            ("Document 2", 0),
            ("evaluation", 1)
        ]
    );
    assert!(!result[0].range.contains(&result[2].range.start));
}

#[test]
fn markdown_headings_nest_by_level() {
    let source = "# Sample\n\n### Detail\n\nDetails.\n\n## Usage\n\nUsage.\n\n# Next\n";
    let result = symbols("README.md", source);
    assert_eq!(
        rows(&result),
        [("Sample", 0), ("Detail", 1), ("Usage", 1), ("Next", 0)]
    );
    assert_eq!(&source[result[2].selection.clone()], "Usage");
    assert!(result[0].range.contains(&source.find("Usage.").unwrap()));
    assert!(!result[1].range.contains(&source.find("Usage.").unwrap()));
    assert!(!result[0].range.contains(&result[3].range.start));
}

#[test]
fn setext_headings_are_listed() {
    let source = "Title\n=====\n\n## Detail\n\nUsage\n-----\n\n### Example\n";
    let result = symbols("README.markdown", source);
    assert_eq!(
        rows(&result),
        [("Title", 0), ("Detail", 1), ("Usage", 1), ("Example", 2)]
    );
    assert_eq!(result[1].range.end, result[2].range.start);
}

#[test]
fn a_heading_inside_a_fenced_block_is_not_listed() {
    let source = "# Sample\n\n```md\n## Fenced\n```\n\n## Visible\n";
    let result = symbols("README.md", source);
    assert_eq!(rows(&result), [("Sample", 0), ("Visible", 1)]);
}
