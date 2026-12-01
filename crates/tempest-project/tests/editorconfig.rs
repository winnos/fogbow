use std::path::{Path, PathBuf};
use tempest_project::editorconfig::{self, EditorConfig, IndentSize};

fn write(root: &Path, name: &str, text: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn nearest_section_wins_and_root_true_stops_the_walk() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nindent_size=8\ntrim_trailing_whitespace=true\n",
    );
    write(
        temp.path(),
        "src/.editorconfig",
        "root=true\n[*]\nindent_size=2\n[*.ts]\nindent_size=3\n",
    );
    write(
        temp.path(),
        "src/nested/.editorconfig",
        "[*]\nindent_size=6\n[*.ts]\nindent_size=4\n",
    );
    let outer = write(temp.path(), "src/a.ts", "");
    let inner = write(temp.path(), "src/nested/a.ts", "");
    assert_eq!(
        resolve(&outer, temp.path()).indent_size,
        Some(IndentSize::Columns(3))
    );
    let resolved = resolve(&inner, temp.path());
    assert_eq!(resolved.indent_size, Some(IndentSize::Columns(4)));
    assert_eq!(resolved.tab_width, Some(4));
    assert_eq!(resolved.trim_trailing_whitespace, None);
}

#[test]
fn glob_sections_match_by_extension_and_path() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nindent_size=2\n[*.{ts,tsx}]\nindent_style=space\n[src/**/test?.[jt]s]\nindent_size=3\n[/src/main.ts]\nindent_size=6\n",
    );
    for (name, size, spaces) in [
        ("src/main.ts", 6, Some(true)),
        ("src/nested/test1.js", 3, None),
        ("src/nested/test2.ts", 3, Some(true)),
        ("src/view.tsx", 2, Some(true)),
        ("other/src/main.ts", 2, Some(true)),
        ("src/test12.js", 2, None),
    ] {
        let file = write(temp.path(), name, "");
        let resolved = resolve(&file, temp.path());
        assert_eq!(
            resolved.indent_size,
            Some(IndentSize::Columns(size)),
            "{name}"
        );
        assert_eq!(resolved.insert_spaces, spaces, "{name}");
    }
}

#[test]
fn unknown_keys_are_ignored_and_bad_values_fall_back() {
    let temp = tempfile::tempdir().unwrap();
    let file = write(temp.path(), "a.ts", "");
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nindent_style=other\nindent_size=0\ntab_width=-2\ntrim_trailing_whitespace=maybe\ninsert_final_newline=no\nunknown=true\nend_of_line=cr\ncharset=latin1\nmax_line_length=80\n",
    );
    assert_eq!(resolve(&file, temp.path()), EditorConfig::default());
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nINDENT_STYLE=TAB\nindent_size=tab\ntab_width=8\ntrim_trailing_whitespace=TRUE\ninsert_final_newline=false\n",
    );
    assert_eq!(
        resolve(&file, temp.path()),
        EditorConfig {
            insert_spaces: Some(false),
            indent_size: Some(IndentSize::Columns(8)),
            tab_width: Some(8),
            trim_trailing_whitespace: Some(true),
            insert_final_newline: Some(false),
        }
    );
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nindent_size=4\n[*.ts]\nindent_size=unset\ntab_width=unset\n",
    );
    assert_eq!(resolve(&file, temp.path()), EditorConfig::default());
}

#[test]
fn resolution_never_reads_above_the_project_root() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), ".editorconfig", "[*]\nindent_size=8\n");
    let file = write(temp.path(), "project/src/a.ts", "");
    assert_eq!(
        resolve(&file, &temp.path().join("project")),
        EditorConfig::default()
    );
    let outside = write(temp.path(), "outside.ts", "");
    assert_eq!(
        resolve(&outside, &temp.path().join("project")),
        EditorConfig::default()
    );
    let alias = temp.path().join("project/alias.ts");
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    assert_eq!(
        resolve(&alias, &temp.path().join("project")),
        EditorConfig::default()
    );
}

#[test]
fn indent_size_tab_without_tab_width_leaves_the_width_to_settings() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        ".editorconfig",
        "[*]\nindent_style=tab\nindent_size=tab\n",
    );
    let file = write(temp.path(), "a.ts", "");
    assert_eq!(
        resolve(&file, temp.path()),
        EditorConfig {
            insert_spaces: Some(false),
            indent_size: Some(IndentSize::TabWidth),
            ..EditorConfig::default()
        }
    );
}

#[test]
fn root_true_in_a_subdirectory_ignores_the_project_root_file_for_that_subtree_only() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        ".editorconfig",
        "root=true\n[*]\ninsert_final_newline=true\n",
    );
    write(
        temp.path(),
        "vendor/.editorconfig",
        "root=true\n[*]\nindent_size=2\n",
    );
    let vendored = write(temp.path(), "vendor/lib/a.js", "");
    let own = write(temp.path(), "src/a.js", "");
    let resolved = resolve(&vendored, temp.path());
    assert_eq!(resolved.indent_size, Some(IndentSize::Columns(2)));
    assert_eq!(resolved.insert_final_newline, None);
    let resolved = resolve(&own, temp.path());
    assert_eq!(resolved.indent_size, None);
    assert_eq!(resolved.insert_final_newline, Some(true));
}

#[test]
fn indentation_widths_outside_one_through_sixteen_are_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let file = write(temp.path(), "a.ts", "");
    for size in [0, 17, u32::MAX] {
        write(
            temp.path(),
            ".editorconfig",
            &format!("[*]\nindent_size={size}\ntab_width={size}\n"),
        );
        assert_eq!(resolve(&file, temp.path()), EditorConfig::default());
    }
    for size in 1..=16 {
        write(
            temp.path(),
            ".editorconfig",
            &format!("[*]\nindent_size={size}\ntab_width={size}\n"),
        );
        let resolved = resolve(&file, temp.path());
        assert_eq!(resolved.indent_size, Some(IndentSize::Columns(size)));
        assert_eq!(resolved.tab_width, Some(size));
    }
}

fn resolve(file: &Path, root: &Path) -> EditorConfig {
    let plain = editorconfig::resolve(file, root);
    assert_eq!(
        editorconfig::resolve_with_sources(file, root).0,
        plain,
        "source tracking changed the resolved values for {file:?}"
    );
    plain
}
