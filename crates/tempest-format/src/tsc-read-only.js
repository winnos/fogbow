"use strict";

const path = require("node:path");
const [compiler, ...args] = process.argv.slice(1);
const ts = require(path.join(compiler, "../../lib/typescript.js"));

// --noEmit can still write incremental metadata.
const system = {
  ...ts.sys,
  writeFile() {},
  createDirectory() {},
  deleteFile() {},
  setModifiedTime() {},
};
ts.executeCommandLine(system, () => {}, args);
