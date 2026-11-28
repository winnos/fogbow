#![cfg(unix)]

mod support;

use std::{
    ffi::OsStr,
    fs,
    path::Path,
    time::{Duration, Instant},
};

use support::{REAL_TOOL_TIMEOUT, real_tool_project, script_tool as stub_tool, stub_project};
use tempest_format::{Document, Formatted, ToolError, Unavailable, prettier_format};
use tempest_text::{Buffer, LineEnding};

fn format(
    root: &Path,
    file: &str,
    text: &str,
    trusted: bool,
    path_env: Option<&OsStr>,
    timeout: Duration,
) -> Result<Formatted, ToolError> {
    prettier_format(
        &Document {
            project_root: root,
            path: &root.join(file),
            text,
            trusted,
            path_env,
        },
        timeout,
    )
}

fn real_format(root: &Path, file: &str, text: &str) -> Result<Formatted, ToolError> {
    format(root, file, text, true, None, REAL_TOOL_TIMEOUT)
}

#[test]
fn untrusted_document_never_spawns() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", ": > ran\n/bin/cat");
    let result = format(
        root.path(),
        "test.js",
        "x",
        false,
        Some(node.as_os_str()),
        Duration::from_secs(3),
    );
    assert!(!root.path().join("ran").exists());
    assert!(matches!(
        result,
        Err(ToolError::Unavailable(Unavailable::Untrusted))
    ));
}

#[test]
fn stub_receives_the_absolute_path_argument_and_the_text() {
    let (root, node) = stub_project();
    stub_tool(
        root.path(),
        "prettier",
        "printf '%s\\n' \"$1\" \"$2\"\n/bin/cat",
    );
    let result = format(
        root.path(),
        "space Việt.js",
        "a = 1\n",
        true,
        Some(node.as_os_str()),
        Duration::from_secs(3),
    )
    .unwrap();
    let root = root.path().canonicalize().unwrap();
    assert_eq!(
        result.text,
        format!(
            "--stdin-filepath\n{}\na = 1\n",
            root.join("space Việt.js").display()
        )
    );
}

#[test]
fn exit_two_is_a_failed_step_with_the_stderr_reason() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", "printf 'bad config' >&2; exit 2");
    let result = format(
        root.path(),
        "test.js",
        "x",
        true,
        Some(node.as_os_str()),
        Duration::from_secs(3),
    );
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(2), message }) if message == "bad config")
    );
}

#[test]
fn slow_stub_times_out() {
    let (root, node) = stub_project();
    stub_tool(root.path(), "prettier", "/bin/sleep 2; /bin/cat");
    let start = Instant::now();
    let timeout = Duration::from_millis(300);
    let result = format(
        root.path(),
        "test.js",
        "x",
        true,
        Some(node.as_os_str()),
        timeout,
    );
    assert!(matches!(result, Err(ToolError::TimedOut)));
    assert!(start.elapsed() < timeout * 5);
}

#[test]
fn real_prettier_formats_and_the_edit_reproduces_its_output() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("unformatted.js")).unwrap();
    let result = real_format(root.path(), "unformatted.js", &text).unwrap();
    assert_eq!(
        result.text,
        "const answer = { value: 42, items: [1, 2] };\n"
    );
    let edit = result.edit.unwrap();
    let mut applied = Buffer::new(&text).to_string();
    applied.replace_range(edit.range, &edit.text);
    assert_eq!(applied, result.text);
}

#[test]
fn real_prettier_returns_ignored_input_unchanged() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("ignored.js")).unwrap();
    let result = real_format(root.path(), "ignored.js", &text).unwrap();
    assert_eq!(result.text, text);
    assert!(result.edit.is_none());
    assert!(result.line_ending.is_none());
}

#[test]
fn real_prettier_honors_ancestor_ignores_from_a_nested_package() {
    let root = real_tool_project();
    let package = root.path().join("packages/app");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package.json"), "{}").unwrap();
    fs::write(
        root.path().join(".prettierignore"),
        "/packages/app/root.js\n",
    )
    .unwrap();
    fs::write(
        root.path().join("packages/.prettierignore"),
        "/app/ancestor.js\n",
    )
    .unwrap();
    fs::write(package.join(".prettierignore"), "/local.js\n").unwrap();
    let text = "const ignored={value:42};\n";
    for name in ["root.js", "ancestor.js", "local.js"] {
        let file = format!("packages/app/{name}");
        let result = real_format(root.path(), &file, text).unwrap();
        assert_eq!(result.text, text, "{file}");
        assert!(result.edit.is_none(), "{file}");
    }
    let result = real_format(root.path(), "packages/app/eligible.js", text).unwrap();
    assert_eq!(result.text, "const ignored = { value: 42 };\n");
}

#[test]
fn real_prettier_fails_on_a_file_with_no_parser() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("notes.unknownext")).unwrap();
    let result = real_format(root.path(), "notes.unknownext", &text);
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(2), message }) if message.contains("No parser could be inferred"))
    );
}

#[test]
fn real_prettier_fails_on_a_syntax_error() {
    let root = real_tool_project();
    let result = real_format(root.path(), "unformatted.js", "const x = ;\n");
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(2), message }) if message.contains("SyntaxError"))
    );
}

#[test]
fn real_prettier_reports_default_lf_and_configured_crlf() {
    let root = real_tool_project();
    let text = "const x={a:1}\r\n";
    let default = real_format(root.path(), "unformatted.js", text).unwrap();
    assert_eq!(default.text, "const x = { a: 1 };\n");
    assert_eq!(default.line_ending, Some(LineEnding::Lf));
    fs::write(root.path().join(".prettierrc"), r#"{"endOfLine":"crlf"}"#).unwrap();
    let configured = real_format(root.path(), "unformatted.js", text).unwrap();
    assert_eq!(configured.text, "const x = { a: 1 };\r\n");
    assert_eq!(configured.line_ending, None);
}
