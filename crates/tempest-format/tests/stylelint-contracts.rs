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
