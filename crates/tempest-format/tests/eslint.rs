#![cfg(unix)]

mod support;

use std::{ffi::OsStr, fs, path::Path, time::Duration};

use support::{REAL_TOOL_TIMEOUT, real_tool_project, stub_project, stub_tool};
use tempest_format::{Document, LintReport, ToolError, Unavailable, eslint_lint};

fn lint(
    root: &Path,
    file: &str,
    text: &str,
    trusted: bool,
    path_env: Option<&OsStr>,
    timeout: Duration,
) -> Result<LintReport, ToolError> {
    eslint_lint(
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

fn stub_lint(script: &str, trusted: bool) -> Result<LintReport, ToolError> {
    let (root, path) = stub_project();
    stub_tool(root.path(), "eslint", script);
    lint(
        root.path(),
        "test.js",
        "x",
        trusted,
        Some(path.as_os_str()),
        Duration::from_secs(3),
    )
}

#[test]
fn untrusted_document_never_spawns() {
    let (root, path) = stub_project();
    stub_tool(
        root.path(),
        "eslint",
        "touch_file=ran\n: > \"$touch_file\"\nprintf '[]'",
    );
    let result = lint(
        root.path(),
        "test.js",
        "x",
        false,
        Some(path.as_os_str()),
        Duration::from_secs(3),
    );
    assert!(!root.path().join("ran").exists());
    assert!(matches!(
        result,
        Err(ToolError::Unavailable(Unavailable::Untrusted))
    ));
}

#[test]
fn exit_one_with_json_is_a_report() {
    let report = stub_lint(r#"printf '%s' '[{"messages":[{"severity":2,"message":"error","line":1,"column":1}]}]'; exit 1"#, true).unwrap();
    assert_eq!(report.diagnostics[0].message, "error");
}

#[test]
fn invalid_option_is_an_unsupported_version() {
    let result = stub_lint("printf 'Invalid option xyz' >&2; exit 2", true);
    assert!(
        matches!(result, Err(ToolError::Unsupported(message)) if message == "Unsupported ESLint version")
    );
}

#[test]
fn exit_two_is_a_failure_with_the_stderr_reason() {
    let result = stub_lint("printf 'incorrect config' >&2; exit 2", true);
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(2), message }) if message == "incorrect config")
    );
}

#[test]
fn real_eslint_reports_an_ignored_file_as_ignored() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("skipped.js")).unwrap();
    let report = lint(
        root.path(),
        "skipped.js",
        &text,
        true,
        None,
        REAL_TOOL_TIMEOUT,
    )
    .unwrap();
    assert!(report.ignored);
    assert!(report.diagnostics.is_empty());
}

#[test]
fn real_eslint_reports_a_syntax_error_as_a_fatal_diagnostic() {
    let root = real_tool_project();
    let report = lint(
        root.path(),
        "lint.js",
        "const x = ;\n",
        true,
        None,
        REAL_TOOL_TIMEOUT,
    )
    .unwrap();
    let m = &report.diagnostics[0];
    assert!(m.fatal);
    assert_eq!(m.rule, None);
    assert_eq!(m.range, 10..10);
}

#[test]
fn real_eslint_config_error_is_a_failure() {
    let root = real_tool_project();
    fs::write(
        root.path().join("eslint.config.mjs"),
        r#"export default [{ rules: { "unknown-tempest-rule": "error" } }];"#,
    )
    .unwrap();
    let result = lint(root.path(), "lint.js", "", true, None, REAL_TOOL_TIMEOUT);
    assert!(
        matches!(result, Err(ToolError::Failed { code: Some(2), message }) if message.contains("unknown-tempest-rule"))
    );
}
