use std::{path::Path, process::Command};

#[test]
fn stylelint_edit_info_whole_file_fix_and_scss_error() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    if !fixture.join("node_modules/.bin/stylelint").is_file() {
        eprintln!("Skipping Stylelint contracts. Run fixtures/web-sample/prepare.sh first.");
        return;
    }

    let output = Command::new("node")
        .current_dir(fixture)
        .args([
            "--input-type=module",
            "--eval",
            r##"
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import stylelint from "stylelint";

const codeFilename = "styles/app.css";
const code = await readFile(codeFilename, "utf8");
const inspected = await stylelint.lint({ code, codeFilename, computeEditInfo: true });
const warning = inspected.results[0].warnings.find(({ rule }) => rule === "color-hex-length");
assert(warning, "expected a color-hex-length warning in styles/app.css");
assert.deepEqual(warning.fix, { text: "9", range: [22, 26] });

const { range: [start, end], text } = warning.fix;
const edited = code.slice(0, start) + text + code.slice(end);
assert.equal(edited, code.replace("#6699ff", "#69f"));
const relinted = await stylelint.lint({ code: edited, codeFilename });
assert(!relinted.results[0].warnings.some(({ rule }) => rule === "color-hex-length"));

const fixed = await stylelint.lint({ code, codeFilename, fix: true });
assert.equal(fixed.errored, false);
assert.match(fixed.code, /--accent: #69f;/);
assert.equal(fixed.output, fixed.code);
console.log("Q7 hex fix:", JSON.stringify(warning.fix));
console.log("Q7 whole-file fix: code and deprecated output contain the same CSS");

const scssFile = "styles/theme.scss";
const scss = await readFile(scssFile, "utf8");
const withoutSyntax = await stylelint.lint({
    code: scss,
    codeFilename: scssFile,
    config: { rules: { "color-hex-length": "short" } },
});
const [result] = withoutSyntax.results;
assert.equal(withoutSyntax.errored, true);
assert.equal(result.errored, true);
assert.deepEqual(result.parseErrors, []);
assert.deepEqual(result.warnings, [{
    line: 3, column: 4, endLine: 3, endColumn: 8,
    rule: "CssSyntaxError", severity: "error",
    text: "Unknown word SCSS (CssSyntaxError)",
}]);
console.log("Q7 SCSS warning:", JSON.stringify(result.warnings[0]));

const configured = await stylelint.lint({ code: scss, codeFilename: scssFile });
assert(configured.results[0].warnings.every(({ rule }) => rule !== "CssSyntaxError"));
"##,
        ])
        .output()
        .expect("launch Node for Stylelint contracts");

    assert!(
        output.status.success(),
        "Stylelint probe failed ({})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{}", String::from_utf8_lossy(&output.stdout));
}

#[cfg(unix)]
#[test]
fn stylelint_worker_publishes_pinned_css_and_scss_diagnostics() {
    use std::{fs, os::unix::fs::symlink, sync::mpsc, time::Duration};
    use tempest_format::{StylelintPosition, StylelintSeverity, StylelintWorker};

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/web-sample")
        .canonicalize()
        .unwrap();
    assert!(
        fixture.join("node_modules/.bin/stylelint").is_file(),
        "Run fixtures/web-sample/prepare.sh first"
    );

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    symlink(fixture.join("node_modules"), root.join("node_modules")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{
        "devDependencies": {"stylelint":"16.26.1"},
        "stylelint": {"rules":{"color-hex-length":"short"}}
    }"#,
    )
    .unwrap();
    let (finished, exit) = mpsc::channel();
    let worker = StylelintWorker::spawn(root, true, None, move || {
        let _ = finished.send(());
    })
    .unwrap();
    let lint = |name: &str| {
        let (send, receive) = mpsc::channel();
        worker.lint(
            root.join(name),
            fs::read_to_string(
                fixture
                    .join("styles")
                    .join(Path::new(name).file_name().unwrap()),
            )
            .unwrap(),
            move |result| send.send(result).unwrap(),
        );
        receive
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap()
    };

    let rows = lint("app.css");
    let hex = rows
        .iter()
        .find(|row| row.rule.as_deref() == Some("color-hex-length"))
        .unwrap();
    assert_eq!(
        hex.start,
        StylelintPosition {
            line: 1,
            column: 12
        }
    );
    assert_eq!(
        hex.end,
        StylelintPosition {
            line: 1,
            column: 19
        }
    );

    let source = format!(
        "\u{feff}/* 🧪 */\r\n{}",
        fs::read_to_string(fixture.join("styles/app.css"))
            .unwrap()
            .replace('\n', "\r\n")
    );
    let (send, receive) = mpsc::channel();
    worker.inspect(root.join("app.css"), source.clone(), move |result| {
        send.send(result).unwrap();
    });
    let rows = receive
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let edit = rows
        .iter()
        .find(|row| row.rule.as_deref() == Some("color-hex-length"))
        .and_then(|row| row.fix.as_ref())
        .expect("worker must expose the pinned edit info");
    let offset = source[..source.find("#6699ff").unwrap() + 2]
        .encode_utf16()
        .count();
    assert_eq!(edit.range, [offset, offset + 4]);
    let mut edited: Vec<_> = source.encode_utf16().collect();
    edited.splice(edit.range[0]..edit.range[1], edit.text.encode_utf16());
    let expected = source.replace("#6699ff", "#69f");
    assert_eq!(String::from_utf16(&edited).unwrap(), expected);

    let (send, receive) = mpsc::channel();
    worker.fix(root.join("app.css"), source, move |result| {
        send.send(result).unwrap();
    });
    assert_eq!(
        receive
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap(),
        Some(expected)
    );

    let rows = lint("theme.scss");
    let [syntax] = rows.as_slice() else {
        panic!("expected one syntax diagnostic, got {rows:?}")
    };
    assert_eq!(syntax.rule.as_deref(), Some("CssSyntaxError"));
    assert_eq!(syntax.message, "Unknown word SCSS (CssSyntaxError)");
    assert_eq!(syntax.severity, StylelintSeverity::Error);
    assert_eq!(syntax.start, StylelintPosition { line: 2, column: 3 });
    assert_eq!(syntax.end, StylelintPosition { line: 2, column: 7 });
    fs::create_dir(root.join("nested")).unwrap();
    let config = root.join("nested/.stylelintrc.json");
    fs::write(
        &config,
        r#"{"customSyntax":"postcss-scss","rules":{"color-hex-length":"short"}}"#,
    )
    .unwrap();
    assert!(
        lint("nested/theme.scss")
            .iter()
            .all(|diagnostic| diagnostic.rule.as_deref() != Some("CssSyntaxError"))
    );

    fs::write(&config, "invalid JSON").unwrap();
    let rows = lint("nested/app.css");
    let [error] = rows.as_slice() else {
        panic!("expected one configuration error, got {rows:?}");
    };
    assert!(error.message.contains("nested/.stylelintrc.json"));
    assert_eq!(error.severity, StylelintSeverity::Error);
    assert_eq!(error.rule, None);

    drop(worker);
    exit.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[cfg(unix)]
#[test]
fn fix_a10_stylelint_warning_strips_both_spellings_of_a_symlinked_root() {
    use std::{fs, os::unix::fs::symlink, sync::mpsc, time::Duration};
    use tempest_format::StylelintWorker;

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/web-sample")
        .canonicalize()
        .unwrap();
    assert!(
        fixture.join("node_modules/.bin/stylelint").is_file(),
        "Run fixtures/web-sample/prepare.sh first"
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    let opened = root.with_file_name("linked-project");
    symlink(&root, &opened).unwrap();
    symlink(fixture.join("node_modules"), root.join("node_modules")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"stylelint":"16.26.1"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".stylelintrc.json"),
        serde_json::json!({
            "plugins": ["./plugin.cjs"],
            "rules": {"test/path": opened.join("linked.css")}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("plugin.cjs"),
        r#"
const stylelint = require("stylelint");
module.exports = stylelint.createPlugin("test/path", (opened) => (root, result) => {
  stylelint.utils.report({
    message: `Check ${root.source.input.file} against ${opened} (test/path)`,
    node: root.first,
    result,
    ruleName: "test/path",
  });
});
"#,
    )
    .unwrap();
    let (finished, exit) = mpsc::channel();
    let worker = StylelintWorker::spawn(&opened, true, None, move || {
        let _ = finished.send(());
    })
    .unwrap();
    let (send, receive) = mpsc::channel();
    worker.lint(opened.join("app.css"), "a {}".into(), move |result| {
        send.send(result).unwrap();
    });
    let rows = receive
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    drop(worker);
    exit.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].message,
        "Check app.css against linked.css (test/path)"
    );
}
