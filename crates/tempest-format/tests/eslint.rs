#![cfg(unix)]

mod support;

use std::{ffi::OsStr, fs, path::Path, time::Duration};

use support::{REAL_TOOL_TIMEOUT, real_tool_project, script_tool as stub_tool, stub_project};
use tempest_format::{
    Document, Fixed, LintReport, Severity, ToolError, Unavailable, eslint_fix, eslint_lint,
};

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

fn fix(root: &Path, file: &str, text: &str) -> Fixed {
    eslint_fix(
        &Document {
            project_root: root,
            path: &root.join(file),
            text,
            trusted: true,
            path_env: None,
        },
        REAL_TOOL_TIMEOUT,
    )
    .unwrap()
}

#[test]
fn real_eslint_fix_rewrites_fixable_problems_and_keeps_the_rest() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("fixable.js")).unwrap();
    let fixed = fix(root.path(), "fixable.js", &text);
    assert_eq!(fixed.formatted.text, "const a = 1;\nconst b = a;\n");
    let edit = fixed.formatted.edit.unwrap();
    let mut applied = text;
    applied.replace_range(edit.range, &edit.text);
    assert_eq!(applied, fixed.formatted.text);
    let [warning] = fixed.remaining.diagnostics.as_slice() else {
        panic!("expected one warning")
    };
    assert_eq!(warning.rule.as_deref(), Some("no-unused-vars"));
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(&applied[warning.range.clone()], "b");
}

#[test]
fn real_eslint_fix_on_clean_source_has_no_edit() {
    let root = real_tool_project();
    let text = "export const a = 1;\n";
    let fixed = fix(root.path(), "lint.js", text);
    assert_eq!(fixed.formatted.text, text);
    assert!(fixed.formatted.edit.is_none());
    assert!(fixed.remaining.diagnostics.is_empty());
    assert!(!fixed.remaining.ignored);
}

#[test]
fn real_eslint_fix_on_an_ignored_file_has_no_edit_and_is_ignored() {
    let root = real_tool_project();
    let text = fs::read_to_string(root.path().join("skipped.js")).unwrap();
    let fixed = fix(root.path(), "skipped.js", &text);
    assert_eq!(fixed.formatted.text, text);
    assert!(fixed.formatted.edit.is_none());
    assert!(fixed.remaining.diagnostics.is_empty());
    assert!(fixed.remaining.ignored);
}

#[test]
fn real_eslint_without_a_config_file_is_a_failure_not_a_clean_report() {
    let root = real_tool_project();
    fs::remove_file(root.path().join("eslint.config.mjs")).unwrap();
    let result = lint(
        root.path(),
        "lint.js",
        "missing()\n",
        true,
        None,
        REAL_TOOL_TIMEOUT,
    );
    assert!(
        matches!(&result, Err(ToolError::Failed { code: Some(2), message }) if message.contains("config")),
        "{result:?}"
    );
}

#[test]
fn fixes_and_suggestions_use_normalized_bytes_after_bom_unicode_and_crlf() {
    let (root, path) = stub_project();
    fs::write(
        root.path().join("eslint-fixes-output.json"),
        include_bytes!("fixtures/eslint-fixes-output.json"),
    )
    .unwrap();
    stub_tool(root.path(), "eslint", "/bin/cat eslint-fixes-output.json");
    let source = "\u{feff}\"🚀\";x\r\nlet tiếng = 1;\r\n";
    let report = lint(
        root.path(),
        "test.js",
        source,
        true,
        Some(path.as_os_str()),
        REAL_TOOL_TIMEOUT,
    )
    .unwrap();
    let [bom, name, constant] = report.diagnostics.as_slice() else {
        panic!("expected BOM, name and constant diagnostics");
    };
    let normalized = source.replace("\r\n", "\n");
    let bom_fix = bom.fix.as_ref().unwrap();
    assert_eq!(&normalized[bom_fix.range.clone()], "\u{feff}");
    assert_eq!(bom_fix.text, "");
    assert_eq!(&normalized[name.range.clone()], "x");
    let [replace, delete] = name.suggestions.as_slice() else {
        panic!("expected two suggestions");
    };
    assert_eq!(replace.description, "Replace x with y");
    assert_eq!(replace.fix.range, name.range);
    assert_eq!(replace.fix.text, "y");
    assert_eq!(delete.description, "Delete x");
    assert_eq!(delete.fix.range, name.range);
    assert_eq!(delete.fix.text, "");
    let const_fix = constant.fix.as_ref().unwrap();
    assert_eq!(&normalized[constant.range.clone()], "tiếng");
    assert_eq!(&normalized[const_fix.range.clone()], "let");
    assert_eq!(const_fix.text, "const");
}

#[test]
fn real_eslint_prefer_arrow_callback_fix_preserves_a_bom() {
    fn copy_fixture(source: &Path, destination: &Path) {
        for entry in fs::read_dir(source).unwrap().map(Result::unwrap) {
            if matches!(
                entry.file_name().to_str(),
                Some("node_modules" | "perf" | "stress")
            ) {
                continue;
            }
            let target = destination.join(entry.file_name());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                fs::create_dir(&target).unwrap();
                copy_fixture(&entry.path(), &target);
            } else if kind.is_file() {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let root = support::project();
    copy_fixture(&sample, root.path());
    let modules = sample.join("node_modules");
    assert!(modules.is_dir(), "Run fixtures/ts-sample/prepare.sh first");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(modules.join("eslint/package.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], "10.14.0");
    std::os::unix::fs::symlink(
        modules.canonicalize().unwrap(),
        root.path().join("node_modules"),
    )
    .unwrap();
    fs::write(
        root.path().join("eslint.config.js"),
        r#"module.exports = [{ rules: { "prefer-arrow-callback": "error" } }];"#,
    )
    .unwrap();

    let source = "\u{feff}const label = \"tiếng 🚀\";\n[1].map(function (n) { return n + 1; });\n";
    let expected = "\u{feff}const label = \"tiếng 🚀\";\n[1].map((n) => { return n + 1; });\n";
    let report = lint(
        root.path(),
        "util.js",
        source,
        true,
        None,
        REAL_TOOL_TIMEOUT,
    )
    .unwrap();
    let [diagnostic] = report.diagnostics.as_slice() else {
        panic!("expected one prefer-arrow-callback diagnostic");
    };
    assert_eq!(diagnostic.rule.as_deref(), Some("prefer-arrow-callback"));
    let autofix = diagnostic.fix.as_ref().unwrap();
    assert_eq!(autofix.text, "(n) =>");
    let mut applied = source.to_owned();
    applied.replace_range(autofix.range.clone(), &autofix.text);
    assert_eq!(applied, expected);
    assert_eq!(fix(root.path(), "util.js", source).formatted.text, expected);
}
