"use strict";

const { realpathSync } = require("node:fs");
const { createRequire } = require("node:module");
const path = require("node:path");
const readline = require("node:readline");
const { pathToFileURL } = require("node:url");

const writeReply = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);

async function localStylelint(modules) {
  const local = createRequire(path.join(modules, "..", "package.json"));
  const entry = realpathSync(local.resolve("stylelint"));
  const packageDir = realpathSync(path.join(modules, "stylelint"));
  if (!entry.startsWith(packageDir + path.sep)) {
    throw new Error("Project-local Stylelint was not found");
  }
  return (await import(pathToFileURL(entry).href)).default;
}

function diagnostic(warning, bom = 0) {
  const position = (line, column) => ({
    line: Math.max(0, (line ?? 1) - 1),
    column: Math.max(0, (column ?? 1) - 1),
  });
  const start = position(warning.line, warning.column);
  return {
    start,
    end: warning.endLine == null || warning.endColumn == null
      ? start
      : position(warning.endLine, warning.endColumn),
    severity: warning.rule === "CssSyntaxError" || warning.severity === "error" ? "error" : "warning",
    message: warning.text,
    rule: warning.rule ?? null,
    fix: warning.fix && {
      text: warning.fix.text,
      range: warning.fix.range.map(offset => offset + bom),
    },
  };
}

async function answer({ id, file, text, cwd, configFile, modules, root, openedRoot, mode }) {
  const roots = [root, openedRoot].sort((left, right) => right.length - left.length);
  const relativeMessage = (message) => {
    for (const dir of roots) {
      if (dir === path.parse(dir).root) continue;
      const prefix = dir.endsWith(path.sep) ? dir : dir + path.sep;
      message = message.replaceAll(pathToFileURL(prefix).href, "").replaceAll(prefix, "");
    }
    return message;
  };
  try {
    const stylelint = await localStylelint(modules);
    // PostCSS strips the leading BOM before computing edit offsets.
    const bom = mode === "inspect" && text.startsWith("\uFEFF") ? 1 : 0;
    const { results, code } = await stylelint.lint({
      code: text.slice(bom),
      codeFilename: file,
      cwd,
      configFile,
      fix: mode === "fix",
      computeEditInfo: mode === "inspect",
    });
    const warnings = results.filter(result => !result.ignored)
      .flatMap(result => result.warnings);
    const syntaxError = mode === "fix" && warnings.find(row => row.rule === "CssSyntaxError");
    return {
      id,
      diagnostics: warnings.map(warning => diagnostic({
        ...warning,
        text: relativeMessage(warning.text),
      }, bom)),
      code: mode === "fix" && results.some(result => !result.ignored) ? code : undefined,
      error: syntaxError ? relativeMessage(syntaxError.text) : undefined,
    };
  } catch (error) {
    const text = relativeMessage(error instanceof Error ? error.message : String(error));
    return {
      id,
      diagnostics: [diagnostic({ text, severity: "error" })],
      error: mode === "fix" ? text : undefined,
    };
  }
}

// Close even if a plugin still has timers when the editor closes the pipe.
process.stdin.on("end", () => process.exit(0));
const input = readline.createInterface({ input: process.stdin, terminal: false });
(async () => {
  for await (const line of input) {
    const response = await answer(JSON.parse(line));
    if (!writeReply("\n" + JSON.stringify(response) + "\n")) {
      await new Promise(resolve => process.stdout.once("drain", resolve));
    }
  }
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
  input.close();
  process.stdin.destroy();
});
