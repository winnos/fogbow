"use strict";

const { Console } = require("node:console");
const writeReply = process.stdout.write.bind(process.stdout);
global.console = new Console(process.stderr);
process.stdout.write = process.stderr.write.bind(process.stderr);

const keys = ["tabWidth", "useTabs", "singleQuote", "semi", "trailingComma", "bracketSpacing"];

function styleOptions(config) {
  if (config === null) return null;
  return Object.fromEntries(keys.map(key => [key, config[key]]));
}

async function readStyle() {
  const [file, prettierModule] = process.argv.slice(1);
  const prettier = require(prettierModule);
  return {
    with_editorconfig: styleOptions(await prettier.resolveConfig(file, { editorconfig: true })),
    without_editorconfig: styleOptions(await prettier.resolveConfig(file, { editorconfig: false })),
    config_file: await prettier.resolveConfigFile(file),
  };
}

readStyle()
  .then(style => writeReply(JSON.stringify(style) + "\n", () => process.exit(0)))
  .catch(error => process.stderr.write(String(error) + "\n", () => process.exit(1)));
