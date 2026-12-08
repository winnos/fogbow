# Formatting and linting

## Project-local tools

`fogbow-format` runs a trusted project's own Prettier and ESLint. Compute `trusted` with `TrustStore::is_trusted(project_root)` using the same root passed to `discover` or `Document`. Tool configs and plugins can execute project code.

`discover` returns a `ResolvedTool` for the requested `Tool`. The nearest ancestor with a `package.json` sets the working directory. A manifest between the file and the project root must list the tool under `dependencies` or `devDependencies`. Discovery walks from the owning package to the root for an executable in `node_modules/.bin`, so it can find hoisted installs. When a subpackage is opened as the root, discovery ends there and a bin hoisted above it is out of reach.

Discovery reports `Unavailable` for an untrusted root, a file outside the project, an undeclared or missing tool, or Node missing from PATH. Supply the user's login-shell PATH as `path_env` when the GUI launch environment has a restricted PATH. The [runner](process-and-pty.md) uses that PATH for the tool process.

## Format and lint a snapshot

Supply the document's on-disk line-ending form in `Document.text`. Call `prettier_format`, `eslint_lint`, and `eslint_fix` from a background executor. Each runs the tool with the given timeout and an absolute filename. The runner fails the command if stdout exceeds 64 MiB or stderr exceeds 1 MiB. The fixture pins and verifies Prettier **3.9.10** and flat-config ESLint **10.14.0**. [Fixture manifest](../fixtures/ts-sample/package.json)

Prettier runs with `--stdin-filepath` and reads the source on stdin. It honors `.prettierignore` in the file's directory and its ancestors through the project root. An ignored file comes back unchanged. Exit 0 supplies formatted text. A nonzero exit produces a `ToolError` with the exit status and leading stderr lines.

ESLint runs with `--stdin --stdin-filename <path> --format json --no-warn-ignored`. ESLint 10 resolves flat configuration starting at the linted file's directory. Exits 0 and 1 supply a `LintReport`. An empty JSON array signals an ignored file. Exit 2 with `Invalid option` maps to an unsupported version. Other nonzero exits of 2 or higher report tool failures. Invalid JSON reports an output error.

A `Diagnostic` has an LF-normalized byte range converted from ESLint's UTF-16 columns. The report carries the rule, severity, and fatal flag. A parse error without an end position has an empty range.

Fixing adds `--fix-dry-run`. `Fixed` contains the ESLint output as `Formatted`, with remaining diagnostics relative to the fixed source. A missing output field leaves the source unchanged. A `Formatted` value carries the full result and a single `TextEdit` against the original normalized text. The optional line-ending change is separate from the text edit. `trimmed_edit` computes the same representation for two snapshots.

## Format on save

`SaveRequest.steps` defines the pipeline order and each step's timeout. Use ESLint fix followed by Prettier for the usual sequence. Each step reads the last good text. Missing or unavailable tools produce skipped reports. Failed commands and fatal diagnostics produce failed reports. The pipeline continues to later steps in both cases.

`run_on_save` blocks on the calling thread. It observes cancellation between steps and before returning the final edit. A tool already running uses its step timeout. `start_on_save` runs the same pipeline on a worker thread and calls its completion callback once on that thread. The caller queues the `SaveOutcome` back to the editor, checks that the buffer version still matches the original snapshot, applies the edit and line-ending change, and writes the file.

Real-tool tests use a 60-second per-tool timeout. Prepare the pinned dependencies with [fixtures/ts-sample/prepare.sh](../fixtures/ts-sample/prepare.sh) before the tests. See the public exports in [fogbow-format](../crates/fogbow-format/src/lib.rs).

## Project check

In a trusted folder with a root `tsconfig.json`, **Problems → Project Errors**
checks the TypeScript project from the project root.
Fogbow runs Node from PATH and uses `node_modules/typescript/bin/tsc`, or
`bin/tsc` next to the configured `typescript.tsdk` directory. Fileless compiler
errors appear under **Project**. An open file's TypeScript diagnostics take
precedence as soon as the language server publishes for it, even if the batch
is empty.

The **File** tab shows those merged results for the active file.

A completed save schedules a check after one second. Saves during a check
queue one follow-up. When a check exceeds two minutes, automatic checks pause
until you reopen the project or turn `problems.projectErrors` off and back on.

Power Save Mode pauses automatic project checks and keeps the last report
visible. When a save completes while paused, Fogbow queues one check for
when Power Save ends. Choose **Refresh Project Errors** from the Command
Palette or click **Refresh** in the Project Errors header to check on demand,
including during Power Save.

The check covers the root config and its project references. TypeScript reads
referenced source directly, so this check needs no build outputs and writes no
JavaScript, declarations, or incremental metadata.

The read-only TypeScript check can receive static bundler aliases as a JSON
argument. It merges absolute project targets into the parsed compiler
options where `paths` has no equivalent key. The resulting options stay in
the compiler process. [Import alias resolution](alias-resolution.md)

## ESLint worker

`EslintWorker` lints unsaved text using a trusted project's local ESLint package
and reports zero-based lines and UTF-16 columns. Fix returns the resulting text
and diagnostics in that text's coordinates. Apply the snapshot as changed line
hunks to preserve breakpoints and other state on unchanged lines.

Detection walks from the file's directory up to the project root, so a root
config covers nested packages. The nearest package manifest sets ESLint's
working directory. ESLint 9 and later prefer flat config through the project
root. ESLint 8 prefers legacy config. ESLint 10 reports a migration diagnostic
for a project with only legacy config.

A caller deadline, such as the 10-second save step, ends the wait and leaves
the worker running. Cancelling a save during its ESLint fix restarts the
worker so it can handle the next request. The hang watchdog allows 60 seconds for a new ESLint
instance to load configuration and 30 seconds for later requests to that
instance. A crash or hang kills and reaps the process group. The worker can
restart once and logs the reason and its bounded stderr tail. Restarting the
worker resets that allowance. Per-call tools such as `tsc` can outlive an editor
crash or SIGKILL until they exit.

The next request reloads the cached instance after a config or package manifest
changes on disk. The editor can also invalidate it after a config save.
Prepare the opt-in real worker tests with [prepare.sh](../fixtures/ts-sample/prepare.sh).

## ESLint in the editor

Fogbow lints open JavaScript and TypeScript files when the trusted project
declares and has installed ESLint and supplies a flat or legacy config. ESLint
checks the open file on load, 400 ms after typing stops, and after a save.
Hover a diagnostic or open **Problems** to see the rule beside the message.
Invalid config appears as an error at line 1, column 1.

**Syntax Only** and **None** pause automatic linting for the selected file.
**Power Save Mode** pauses it for all files. Fogbow removes the affected
ESLint diagnostics and lints each eligible open file once as it resumes.
During Power Save, Fogbow defers automatic reloads from ESLint configuration
and package manifest saves, then applies the pending reload once Power Save
ends. Explicit fixes and configured ESLint fixes on save remain available.

Choose **Edit → Fix All ESLint Problems** to apply the project's automatic fixes
as one undo step. If you edit the file or start composing text before the
request returns, Fogbow keeps your input. Set `eslint.enabled` to `false`
to clear ESLint diagnostics and stop the worker.

If the folder is untrusted, reopen it and choose **Trust** to enable ESLint.
After ESLint stops following a second crash, the status bar shows the reason.
Switch to a tab that
[shows the TypeScript status widget](language-features.md#typescript-server-memory)
and run **Restart Language Server** to replace the worker and lint the open
files again.

## Reformat Code

Press ⌥⌘L or choose **Edit → Reformat Code** in a writable JavaScript,
TypeScript, CSS, SCSS, Less, HTML or Rust editor. One Undo restores the
original text.

For CSS, SCSS, Less and HTML, Fogbow uses declared Prettier first, then the
primary CSS or HTML language server when Prettier is disabled or undeclared.
The server needs range formatting support to reformat a selection.

The TypeScript formatter requires a ready server. With a selection, Fogbow
applies only edits inside the selection. The formatter receives the effective
indent size, tab width and indent style. The pinned TypeScript server applies
these indentation options and can trim trailing whitespace. It leaves final
newlines unchanged. Fogbow applies the EditorConfig trailing-whitespace and
final-newline rules to the whole-file result in the same undo step.

### Prettier in the editor

When `prettier.enabled` is true, Fogbow uses the project's Prettier if a
`package.json` between the file's directory and the project root declares
`prettier` with a string version in `dependencies` or `devDependencies`.
Prettier reads the project's configuration, if present, and honors
`.prettierignore`. With a selection, Fogbow applies only changes inside that
selection. Whole-file reformat applies Prettier's line ending in the same Undo
step as the text changes. An ignored file stays unchanged.

Prettier requires a trusted project, Node.js on PATH and an installed
project-local Prettier. When Prettier is unavailable or fails, Fogbow keeps
the buffer unchanged and shows the reason in the status bar. Set
`prettier.enabled` to false to use the primary language server's formatter.

The editor's [actions on save](settings.md#actions-on-save) share the editor's
Optimize Imports, ESLint worker and formatter entry points. The
`fogbow-format::run_on_save` helper described above is a separate library API.
`actionsOnSave.reformatWeb` enables reformatting on ⌘S for CSS, SCSS, Less,
HTML, Vue and Svelte when Prettier or their language server is available.
The setting also covers Rust and defaults to off.

The status bar shows the current step and its position, such as
`Save: Reformat (3/4)`. Click × to skip the remaining tool steps.
EditorConfig cleanup still runs before the write if the document is current.
If the document changed or has an active composition, the save writes the
last safe snapshot and leaves later edits in the editor.

In Rust files, Reformat Code uses rust-analyzer and the toolchain's rustfmt.
Selection formatting is available when rust-analyzer advertises it. If the
server is missing, the action is disabled and its Command Palette row shows
the install hint. Errors from the formatter appear in the status bar.

## Effective code style

In a trusted folder Fogbow runs the project's Prettier and ESLint to read their configuration when a file opens.
The formatter that will run owns its formatting preferences. When Prettier is
selected, its config, EditorConfig as read by Prettier, and Prettier's defaults
determine indentation size and style, quotes, semicolons, trailing commas and
spaces inside braces, in that order. Prettier leaves the insides of brackets
unpadded. Otherwise, indentation follows EditorConfig, ESLint's `indent` rule,
then editor settings. Other preferences follow the matching ESLint rule, then
Fogbow's [code-style settings](settings.md#code-style). Type-only imports use
ESLint or settings with either formatter, and import path style uses settings.

Enter, Tab, Reindent Lines and Complete Current Statement use the effective
indentation. EditorConfig and editor settings determine the displayed tab
width. In tabs mode, each indentation level uses one displayed tab width.

Saving a style config, changing it on disk, or updating settings refreshes
the open files. In untrusted folders Fogbow reads EditorConfig and uses the
editor settings as fallbacks. Until the tool results arrive, the same fallback
applies.

Fogbow sends the open file’s effective style to the TypeScript server before
formatting and requests that generate edits. A style change takes effect on
the next request without a restart.

| Effective preference | TypeScript server option |
| --- | --- |
| Indent size, displayed tab width, tabs or spaces | `indentSize`, `tabSize`, `convertTabsToSpaces` |
| Semicolons | `semicolons` (`ignore` for Auto, `insert` or `remove`) |
| Spaces inside nonempty braces | `insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces` |
| Spaces inside nonempty brackets | `insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets` |
| Quotes in generated edits | `quotePreference` |
| Type-only imports | `preferTypeOnlyAutoImports` |
| Import path style | `importModuleSpecifierPreference` |

Import quotes follow the quote style through the server’s shared
`quotePreference`. TypeScript Reformat uses the format options in the table.
Quick fixes and refactors use the relevant options for generated code.
Completion and import quick fixes use the import preferences. Complete Current
Statement uses the effective indentation and semicolon rule.

The TypeScript formatter has no trailing-comma option. Prettier applies its
own trailing-comma setting when it formats.

### Code Style page

Choose **Code Style…** from the Command Palette or select **Editor → Code Style**
in the Settings dialog. The read-only page shows the active JavaScript or
TypeScript file’s effective preferences, formatter and sources. With no covered
file active, it shows the project defaults.

Source paths are relative to the project root. EditorConfig sources include the
line number when available. A registry value shows **Fogbow settings** when
it differs from its default and **default** when it matches. In an untrusted
folder, the page shows why Prettier and ESLint configuration was skipped.

During a refresh, the page marks the previous values as refreshing. It shows
settings and defaults until the first resolution. The trailing-comma row
identifies the TypeScript formatter’s limitation.

## Stylelint

In a trusted project that declares Stylelint and has a local
`node_modules/.bin/stylelint`, Fogbow lints CSS, SCSS and Less on open, on
save and after a short pause while editing. Node.js must be on PATH. Fogbow
looks from the file's directory to the project root for the nearest
`.stylelintrc`, `.stylelintrc.*`, `stylelint.config.*` or `stylelint` field in
`package.json`. Stylelint applies the project's rules, custom syntax and
ignore settings.

Warnings and errors appear in the editor and in Problems with the Stylelint
rule as their code. If Stylelint reports a `CssSyntaxError`, for example when
SCSS needs a project-defined `customSyntax`, Fogbow shows the error at the
range Stylelint reports.

Turn automatic linting off with **Enable Stylelint** in **Settings → Web
Languages** (`stylelint.enabled`). Power Save Mode stops the worker and clears
its diagnostics. Fogbow lints open stylesheets once when Power Save ends.

Press ⌥↵ on a warning to open the **Stylelint** section of the context
actions popup. `Stylelint: Fix <rule>` applies the edit supplied for that
warning when your installed Stylelint provides it. Choose **Stylelint: Fix
current file** or run **Fix All Stylelint Problems** from the Command Palette
to apply all available fixes for the current file in one undo step.

Set `actionsOnSave.stylelintFix` to `true` to apply Stylelint fixes on ⌘S. The
setting defaults to `false`. The save pipeline runs Stylelint before web
reformatting. With Stylelint enabled, explicit fixes and fixes on save remain
available in Power Save Mode.

## Ruff

Ruff reports Python diagnostics in the editor and in Problems alongside the
Python type checker. In a trusted project Fogbow uses the
[Python tool lookup order](language-features.md#language-server). An untrusted
project can use Ruff from an absolute PATH directory outside the project.
The interpreter menu shows Ruff's status and offers a Copy button for the
install command when Ruff is missing.

Use Ruff 0.5.3 or newer. Set `ruff.enabled` to `false` to disable the server.
Power Save Mode pauses linting as you type and hides Ruff diagnostics until
it ends.

### Reformat Python

Choose **Reformat Code** to format the active Python file with Ruff. With
a selection, Ruff formats the requested range and can expand it to the
surrounding expression. This action requires Ruff.

Set `actionsOnSave.reformatPython` to `true` to format before writing on
⌘S. Fogbow runs EditorConfig cleanup after Ruff. Both manual formatting
and formatting on save are available in Power Save Mode. If formatting
fails during a save, Fogbow reports the failure and writes the file.
