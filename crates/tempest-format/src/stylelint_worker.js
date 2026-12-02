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

function diagnostic(warning) {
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
  };
}

async function answer({ id, file, text, cwd, configFile, modules, root }) {
  try {
    const stylelint = await localStylelint(modules);
    const { results } = await stylelint.lint({ code: text, codeFilename: file, cwd, configFile });
    return {
      id,
      diagnostics: results.filter(result => !result.ignored)
        .flatMap(result => result.warnings.map(diagnostic)),
    };
  } catch (error) {
    let text = error instanceof Error ? error.message : String(error);
    if (root !== path.parse(root).root) {
      const prefix = root + path.sep;
      text = text.replaceAll(pathToFileURL(prefix).href, "").replaceAll(prefix, "");
    }
    return { id, diagnostics: [diagnostic({ text, severity: "error" })] };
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
