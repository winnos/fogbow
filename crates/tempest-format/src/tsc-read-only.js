"use strict";

const path = require("node:path");
const fs = require("node:fs");
const [compiler, project] = process.argv.slice(1);
const ts = require(path.join(compiler, "../../lib/typescript.js"));
const input = fs.readFileSync(0, "utf8");
const overlays = input ? JSON.parse(input) : {};

const visited = new Set();
const diagnostics = [];
const configHost = {
  ...ts.sys,
  onUnRecoverableConfigFileDiagnostic(diagnostic) { diagnostics.push(diagnostic); },
};
function check(config) {
  const absolute = path.resolve(config);
  const canonical = ts.sys.realpath(absolute);
  if (visited.has(canonical)) return;
  visited.add(canonical);
  const parsed = ts.getParsedCommandLineOfConfigFile(absolute, { noEmit: true }, configHost);
  if (!parsed) return;
  const { fileNames, options, projectReferences, errors } = parsed;
  const overlay = overlays[canonical];
  if (overlay) {
    const paths = Object.assign(Object.create(null), options.paths);
    for (const [key, targets] of Object.entries(overlay)) {
      if (!Object.hasOwn(paths, key)) paths[key] = targets;
    }
    options.paths = paths;
  }
  for (const reference of projectReferences ?? []) {
    check(ts.resolveProjectReferencePath(reference));
  }
  const host = ts.createCompilerHost(options);
  // Like the editor's language service, resolve references from their source.
  // A package can be checked before its declarations have been built.
  host.useSourceOfProjectReferenceRedirect = () => true;
  const program = ts.createProgram({
    rootNames: fileNames,
    options,
    host,
    projectReferences,
    configFileParsingDiagnostics: errors,
  });
  for (const diagnostic of ts.getPreEmitDiagnostics(program)) diagnostics.push(diagnostic);
}

check(project);
const ordered = ts.sortAndDeduplicateDiagnostics(diagnostics);
if (ordered.length) {
  ts.sys.write(ts.formatDiagnostics(ordered, {
    getCanonicalFileName: (file) => file,
    getCurrentDirectory: ts.sys.getCurrentDirectory,
    getNewLine: () => "\n",
  }));
  process.exitCode = 1;
}
