# Formatting and linting

## Project-local tools

`tempest-format` runs a trusted project's own Prettier and ESLint. Compute `trusted` with `TrustStore::is_trusted(project_root)` using the same root passed to `discover` or `Document`. Tool configs and plugins can execute project code.

`discover` returns a `ResolvedTool` for the requested `Tool`. The nearest ancestor with a `package.json` sets the working directory. A manifest between the file and the project root must list the tool under `dependencies` or `devDependencies`. Discovery walks from the owning package to the root for an executable in `node_modules/.bin`, so it can find hoisted installs. When a subpackage is opened as the root, discovery ends there and a bin hoisted above it is out of reach.

Discovery reports `Unavailable` for an untrusted root, a file outside the project, an undeclared or missing tool, or Node missing from PATH. Supply the user's login-shell PATH as `path_env` when the GUI launch environment has a restricted PATH. The [runner](process-and-pty.md) uses that PATH for the tool process.

## Format and lint a snapshot

Supply the document's on-disk line-ending form in `Document.text`. Call `prettier_format`, `eslint_lint`, and `eslint_fix` from a background executor. Each runs the tool with the given timeout and an absolute filename. The runner fails the command if stdout exceeds 64 MiB or stderr exceeds 1 MiB. The fixture pins and verifies Prettier **3.9.10** and flat-config ESLint **10.14.0**. [Fixture manifest](../fixtures/ts-sample/package.json)

Prettier runs with `--stdin-filepath` and reads the source on stdin. It looks for `.prettierignore` from the owning package's working directory. An ignored file comes back unchanged. Exit 0 supplies formatted text. A nonzero exit produces a `ToolError` with the exit status and leading stderr lines.

ESLint runs with `--stdin --stdin-filename <path> --format json --no-warn-ignored`. ESLint 10 resolves flat configuration starting at the linted file's directory. Exits 0 and 1 supply a `LintReport`. An empty JSON array signals an ignored file. Exit 2 with `Invalid option` maps to an unsupported version. Other nonzero exits of 2 or higher report tool failures. Invalid JSON reports an output error.

A `Diagnostic` has an LF-normalized byte range converted from ESLint's UTF-16 columns. The report carries the rule, severity, and fatal flag. A parse error without an end position has an empty range.

Fixing adds `--fix-dry-run`. `Fixed` contains the ESLint output as `Formatted`, with remaining diagnostics relative to the fixed source. A missing output field leaves the source unchanged. A `Formatted` value carries the full result and a single `TextEdit` against the original normalized text. The optional line-ending change is separate from the text edit. `trimmed_edit` computes the same representation for two snapshots.

## Format on save

`SaveRequest.steps` defines the pipeline order and each step's timeout. Use ESLint fix followed by Prettier for the usual sequence. Each step reads the last good text. Missing or unavailable tools produce skipped reports. Failed commands and fatal diagnostics produce failed reports. The pipeline continues to later steps in both cases.

`run_on_save` blocks on the calling thread. It observes cancellation between steps and before returning the final edit. A tool already running uses its step timeout. `start_on_save` runs the same pipeline on a worker thread and calls its completion callback once on that thread. The caller queues the `SaveOutcome` back to the editor, checks that the buffer version still matches the original snapshot, applies the edit and line-ending change, and writes the file.

Real-tool tests use a 60-second per-tool timeout. Prepare the pinned dependencies with [fixtures/ts-sample/prepare.sh](../fixtures/ts-sample/prepare.sh) before the tests. See the public exports in [tempest-format](../crates/tempest-format/src/lib.rs).

## Project check

In a trusted folder with a root `tsconfig.json`, **Problems → Project Errors**
runs `tsc --noEmit --pretty false -p tsconfig.json` from the project root.
Tempest runs Node from PATH and uses `node_modules/typescript/bin/tsc`, or
`bin/tsc` next to the configured `typescript.tsdk` directory. Fileless compiler
errors appear under **Project**. An open file's TypeScript diagnostics take
precedence as soon as the language server publishes for it, even if the batch
is empty.

A completed save schedules a check after one second. Saves during a check
queue one follow-up. When a check exceeds two minutes, automatic checks pause
until you reopen the project or turn `problems.projectErrors` off and back on.

The check covers the root config's TypeScript program. Solution-style configs
which list only project references require a separate build-mode check
(`tsc -b`) to visit the referenced projects. TypeScript may write
`.tsbuildinfo` when incremental or composite compilation is enabled.
