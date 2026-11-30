"use strict";

const { Console } = require("node:console");
const { createRequire } = require("node:module");
const path = require("node:path");
const readline = require("node:readline");
const { pathToFileURL } = require("node:url");

const writeReply = process.stdout.write.bind(process.stdout);
const projectConsole = new Console(process.stderr);
for (const method of ["log", "info", "debug"]) {
  console[method] = projectConsole[method].bind(projectConsole);
}
process.stdout.write = process.stderr.write.bind(process.stderr);

const instances = new Map();

async function engineFor(request) {
  const { cwd, config, configFile, reset } = request;
  const key = JSON.stringify([cwd, config]);
  if (reset) instances.delete(key);
  const cached = instances.get(key);
  if (cached) return cached;

  const local = createRequire(path.join(cwd, "package.json"));
  const { ESLint, loadESLint } = local("eslint");
  const legacy = config === "legacy";
  const major = Number(ESLint?.version.split(".")[0]);
  if (legacy && major >= 10) {
    throw new Error("ESLint 10 does not support .eslintrc; migrate to eslint.config.*");
  }
  const Engine = loadESLint ? await loadESLint({ useFlatConfig: !legacy }) : ESLint;
  const instance = { fixing: false };
  const options = { cwd, fix: () => instance.fixing };
  if (!legacy && major < 10
      && path.dirname(configFile) !== cwd && configFile.startsWith(cwd + path.sep)) {
    if (major === 9) {
      const flag = "v10_config_lookup_from_file";
      try {
        instance.engine = new Engine({ ...options, flags: [flag] });
      } catch (error) {
        if (!error.message.includes(flag) && !error.message.includes("Unknown options: flags")) {
          throw error;
        }
      }
    }
    options.overrideConfigFile = configFile;
  }
  instance.engine ??= new Engine(options);
  instances.set(key, instance);
  return instance;
}

function diagnostic(message) {
  const position = (line, column) => ({
    line: Math.max(0, (line ?? 1) - 1),
    column: Math.max(0, (column ?? 1) - 1),
  });
  const start = position(message.line, message.column);
  return {
    start,
    end: message.endLine == null || message.endColumn == null
      ? start
      : position(message.endLine, message.endColumn),
    severity: message.severity === 2 ? "error" : "warning",
    message: message.message,
    rule: message.ruleId ?? null,
    fatal: message.fatal ?? false,
  };
}

async function answer(request) {
  const { id, root, file, text, op } = request;
  try {
    const instance = await engineFor(request);
    if (op === "style") {
      const config = await instance.engine.calculateConfigForFile(file);
      const coreRules = ["quotes", "semi", "comma-dangle", "indent",
        "object-curly-spacing", "array-bracket-spacing"];
      const styleRules = [...coreRules, ...coreRules.map(rule => "@stylistic/" + rule),
        "@typescript-eslint/consistent-type-imports"];
      const configRules = config?.rules ?? {};
      const rules = Object.fromEntries(styleRules
        .filter(rule => Object.prototype.hasOwnProperty.call(configRules, rule))
        .map(rule => [rule, configRules[rule]]));
      const config_file = config ? await instance.engine.findConfigFile?.(file) : undefined;
      return {
        id,
        ready: true,
        report: { ignored: !config, diagnostics: [] },
        style: { rules, config_file },
      };
    }
    instance.fixing = op === "fix";
    if (await instance.engine.isPathIgnored(file)) {
      return { id, ready: true, report: { ignored: true, diagnostics: [] } };
    }
    const [result] = await instance.engine.lintText(text, { filePath: file });
    return {
      id,
      ready: true,
      report: {
        ignored: !result,
        diagnostics: result ? result.messages.map(diagnostic) : [],
      },
      output: result?.output,
      messages: op === "actions" ? result?.messages : undefined,
    };
  } catch (error) {
    let message = error instanceof Error ? error.message : String(error);
    if (root !== path.parse(root).root) {
      const prefix = root + path.sep;
      message = message.replaceAll(pathToFileURL(prefix).href, "").replaceAll(prefix, "");
    }
    return {
      id,
      report: {
        ignored: false,
        diagnostics: [diagnostic({ severity: 2, message, fatal: true })],
      },
    };
  }
}

// An editor crash closes the pipe even if a project's plugin still has timers.
process.stdin.on("end", () => process.exit(0));
const input = readline.createInterface({ input: process.stdin, terminal: false });
(async () => {
  for await (const line of input) {
    const response = await answer(JSON.parse(line));
    // Start on a new line even if a project writes directly to fd 1.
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
