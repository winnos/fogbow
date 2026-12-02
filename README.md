# Tempest

Tempest is a native Rust editor for macOS, licensed [MIT](LICENSE-MIT) OR
[Apache-2.0](LICENSE-APACHE). Milestone 1 supports editing and reading large
JavaScript, TypeScript, TSX, JSX and JSON files, with a lazy project tree,
multiple tabs, grouped undo/redo, Unicode selection and native text input.

TypeScript language-server support includes diagnostics, diagnostic hover,
go to definition (F12 or ⌘-click), and Back/Forward (⌘[ / ⌘]). Definition
jumps into `node_modules` open read-only tabs. Save checks disk modification
time and offers Overwrite/Reload; closing dirty tabs or quitting offers
Save/Don't Save/Cancel. Save All is ⌥⌘S. Dark/light appearance follows macOS
by default.
See [file saving and line-ending policy](docs/file-saving.md) for mixed LF/CRLF files.
See [settings, key bindings and EditorConfig](docs/settings.md) for configuration,
the full action list, and default bindings.
See [find and replace](docs/find-and-replace.md) for search keys, syntax and limits.
See [code folding](docs/code-folding.md) for fold shortcuts, gutter controls and editing rules.
See [language features](docs/language-features.md) for completion, call snippets,
auto-imports, documentation, signature help, symbol navigation, usages, problems and server restart.

## Build and run

Use Rust stable 1.90 or newer, Node.js on PATH, and Xcode with its Metal
compiler available. See [toolchain prerequisites](docs/toolchain-prerequisites.md)
for the machine/toolchain used during development. These commands build locally:

```sh
fixtures/ts-sample/prepare.sh
cargo build --workspace
cargo test --workspace
cargo build --release -p tempest
```

To try a fresh project copy with the exact pinned server and test files:

```sh
fixtures/ts-sample/prepare.sh
TEMPEST_COPY="$(mktemp -d '/tmp/Dự án thử Tempest.XXXXXX')"
cp -R fixtures/ts-sample "$TEMPEST_COPY/ts-sample"
target/release/tempest "$TEMPEST_COPY/ts-sample"
```

`prepare.sh` runs a local `npm install --ignore-scripts`, including
`typescript-language-server` 6.1.0 and TypeScript 5.9.3, and generates the
ignored performance files. It does not install tools globally. Choose **Trust**
for this known fixture, expand the tree, and open `a.ts`. The status bar should
reach `TypeScript ready`; its deliberate type error has a red underline.

For a separate trusted project, install the server and TypeScript locally in
that project (`npm install --save-dev typescript-language-server@6.1.0 typescript@5.9.3`),
or put an existing external installation's `node_modules/.bin` on PATH before
launching Tempest. Tempest does not install a server itself.

See [CSS and HTML language servers](docs/language-features.md#css-and-html-language-servers) for web language server setup.

## Tempest.app

```sh
scripts/bundle-app.sh
```

The script builds `target/release/bundle/Tempest.app` and signs it ad hoc for
local use. macOS may quarantine a distributed copy. Double-click the bundle in
Finder, or open a folder in it from a terminal. This command works whether
Tempest is running or quit. If Tempest is busy, it opens the latest requested
folder once it can switch projects.

```sh
open -a "$PWD/target/release/bundle/Tempest.app" /absolute/path/to/project
```

To pass a project as a command-line argument, quit Tempest first and use an
absolute folder path. The bundle starts with `/` as its working directory.

```sh
open "$PWD/target/release/bundle/Tempest.app" --args /absolute/path/to/project
```

Finder and the Dock launch Tempest with `PATH=/usr/bin:/bin:/usr/sbin:/sbin`.
The language server needs Node.js on the app's PATH, and it also needs
`typescript-language-server` on PATH unless the trusted project supplies its
own server. See [Folder trust and the language server](#folder-trust-and-the-language-server).
If Node is missing, the status bar reports “Node.js is not on PATH”. To start
with your terminal's PATH, quit Tempest and launch it with `open` from that
terminal. Run, test and debug use your login shell's PATH. The unbundled
executable uses the generic Dock icon.

## Folder trust and the language server

On first open, **Don't Trust** is the default. **Trust** persists approval of
the canonical folder. Trusted folders first use their local server, then PATH;
the server may select the project's TypeScript.

Untrusted folders use only a PATH server whose resolved executable is outside
the project, with an explicit path to TypeScript adjacent to that server and
outside the project. Node is resolved to an absolute executable outside the
project; the child uses an external working directory and a PATH containing
only canonical absolute directories outside the project. Node loader options
are removed. The server must report the forced TypeScript version and
`user-setting` source before becoming ready. If either tool is missing,
language support stays off; editing
still works. A Don't Trust answer is not persisted. For example, to use the
fixture's tools as an external installation while opening a different folder:

```sh
PATH="$PWD/fixtures/ts-sample/node_modules/.bin:$PATH" target/release/tempest /path/to/project
```

This controls server and TypeScript selection. It does not sandbox the server
or promise that no project code can run. Trust only folders whose code you
would run yourself.

M6 requires folder trust before reading import alias configuration, reading
project `.npmrc` files, or loading file watcher rules and launching their tools.
Registry access has its own opt-in.
[Alias resolution](docs/alias-resolution.md) · [npm network policy](docs/npm-version-hints.md) · [File watchers](docs/file-watchers.md)

A crashed server is restarted automatically once per session, with open
language documents reattached. After a second crash, relaunch Tempest; there
is no Restart button. `TEMPEST_TSSERVER_MAX_MEMORY_MB` accepts a positive
integer (default 4096 MB); invalid/zero values use the default. It controls
Node's heap limit, not a cap on the whole process's resident memory.

## Large projects and measurements

The tree lists directories lazily off the UI thread and renders visible rows.
Text shaping and syntax queries cover the viewport. Lines above 10,000 bytes
use grapheme-safe segments. Files above 20,000,000 bytes open in editable
large-file mode with highlighting and language support off; the status bar
says so. Files above 256,000,000 bytes are refused before content is read.
These thresholds use decimal bytes and are fixed for M1.

```sh
scripts/prepare-large.sh
cargo build --release -p tempest
scripts/perf.sh final
```

The first command downloads/checks the pinned TypeScript v5.9.3 repository
under ignored `fixtures/large/`. Run measurements on an idle machine with a
stable main display, no concurrent build/capture, and Tempest in the foreground.
The runner warms each scenario and reads its second run, retains logs and
machine context in `target/perf/final/`, and exits nonzero for a missed limit.
Use different labels for three runs of the same binary. See
[measurement methods and current results](docs/performance-measurement.md).
The following known limits are accepted for M1; the next milestone will
investigate renderer stalls and an alternative allocator:

- On DELL P2425H at 100 Hz, scroll frame maxima remain 25–40 ms and display
  ticks are missed, with about 2–3 ms of Tempest CPU work in those slow frames.
- After closing all tabs, PT6(d) RSS remains 145–150 MB above idle because of
  allocator retention; the ownership checks found zero live document owners.
- The physical-key keystroke run remains pending the user's own typing.

These are accepted limitations, not passing measurements.
The approved submitted-frame budgets are p95 ≤10 ms, scroll max ≤20 ms and
missed display ticks ≤1%; all targets remain in `scripts/perf-targets.txt`.
Physical-key latency requires the user's own typing and is recorded separately.

## Squall and diagnostics

Squall is Tempest's token-driven design system. Theme data lives in
`crates/tempest-ui/theme/`; UI code uses the typed state tokens through the
adapter. **A new visual value is a new token**: add it consistently to both
themes and schema rather than embedding a widget literal. Bundle provenance
and licences are in [assets/README.md](crates/tempest-ui/assets/README.md): IBM
Plex Mono is OFL-1.1, and Lucide is ISC/MIT.

After a release build, `scripts/shots.sh final` captures the registered look
scenes in dark and light under `target/shots/final/`. The extra long-name tree
scene is diagnostic; the milestone review's fixed set has 18 scenes/36 PNGs.
The [final visual bar sheet](docs/visual-review.md) records the 36 required PNGs
and pending user verdicts. Screenshots do not replace live menu, input-method,
tooltip or scrolling checks.

The five diagnostic environment variables are:

| Variable | Purpose |
|---|---|
| `TEMPEST_MEASURE=1` | Blocks 1–8 on stderr at quit; input to frame submitted, frames, startup, files, RSS and listings. Presented timing is `n/a`. |
| `TEMPEST_INPUT_LOG=1` | Native input/IME event logging; use on disposable text. |
| `TEMPEST_LSP_LOG=/absolute/path.jsonl` | Protocol trace; may contain project text and paths. |
| `TEMPEST_APPEARANCE=dark` or `light` | Diagnostic appearance override. |
| `TEMPEST_SCENE=<name>` | Arrange a screenshot/performance scene; `target/release/tempest --list-scenes` lists them. |

`TEMPEST_PROFILE=1` adds detailed row tracing to measurement mode for diagnosis;
leave it unset for acceptance batches. The runner owns the internal
`TEMPEST_PROCESS_START_NS` timestamp. None of these adds an in-app settings UI.

Future menu rows remain disabled: New File/Open Folder/Open Recent,
Find/Replace, commenting, Next Problem, and unimplemented tool windows.
Toolbar run configuration/Run/Debug and the stripe's
Structure/Git/Problems/Terminal/Run/Debug are placeholders. Tempest-drawn future
controls explain their milestone in a tooltip; native disabled menu rows follow
macOS and have no tooltip. M1 has no completion, project search, git integration,
terminal, debugger, plugins or packaging/updater.

## Workspace and licences

Thirty-two crates separate the application, UI, text, syntax, language-server,
project, formatting and backend service layers. UI state remains toolkit-free.
Only `tempest` and `tempest-ui` depend on GPUI. `tempest-lsp` depends on neither
UI nor syntax. The commands in [AGENTS.md](AGENTS.md) check build/tests,
formatting, licences, layering and tokens.

Seven crates form the application and editor foundation.

- `tempest` launches the desktop application and wires its services together.
- `tempest-ui` renders the editor and manages application UI state.
- `tempest-text` provides text buffers, editing commands and undo history.
- `tempest-syntax` parses source files and provides syntax highlighting and structure.
- `tempest-lsp` discovers language servers and handles protocol communication.
- `tempest-project` indexes, searches and watches project files. [Project search](docs/project-search.md)
- `tempest-format` runs project-local formatters and linters. [Formatting and linting](docs/format-and-lint.md)

Five gpui-free crates provide the M4 backend services.

- `tempest-process` runs commands and hosts Unix terminal sessions. [Process runner and PTY core](docs/process-and-pty.md)
- `tempest-diff` computes, parses and emits line hunks.
- `tempest-git` provides trusted worktree operations, remote sync and local-history rollback. [Git core](docs/git-core.md)
- `tempest-history` stores, compares and restores file revisions. [Local history core](docs/local-history.md)
- `tempest-run` discovers and runs project scripts. [Project script core](docs/run-scripts.md)

Two gpui-free crates provide the M5 backend services.

- `tempest-dap` launches and attaches Node.js debug sessions. [Debugger core](docs/debugger.md)
- `tempest-test` lists and runs Jest and Vitest tests. [Test-runner core](docs/test-runner.md)

Six gpui-free crates provide the M6 backend services.

- `tempest-emmet` expands HTML, JSX and CSS abbreviations. [Emmet core](docs/emmet.md)
- `tempest-bookmarks` stores project bookmarks and anchors them to edited lines. [Bookmarks core](docs/bookmarks.md)
- `tempest-todo` indexes task markers in source comments. [TODO index](docs/todo-index.md)
- `tempest-resolve` resolves TypeScript and bundler import aliases. [Alias resolution](docs/alias-resolution.md)
- `tempest-npm` provides cached dependency version hints. [npm version hints and network policy](docs/npm-version-hints.md)
- `tempest-watchers` runs configured tools when matching files change. [File watchers](docs/file-watchers.md)

M6 adds the commit graph log, file, folder and line-range history, blame,
stashes and an operations API to `tempest-git`. It adds Mocha, Playwright
and coverage to `tempest-test`. [Git core](docs/git-core.md) · [Test-runner core](docs/test-runner.md)

Post-M6 adds Karma and Cypress to `tempest-test`. [Test-runner core](docs/test-runner.md)

Post-M6 adds cancellable push, fetch, pull and project update, plus file and hunk rollback to `tempest-git`. [Git core](docs/git-core.md)

`tempest-json` parses JSON, JSONC and JSON5 and provides offline schema validation and completion. [JSON core](docs/json.md)

Post-M6 adds named lists and per-branch sets to `tempest-bookmarks`. [Bookmarks core](docs/bookmarks.md)

- `tempest-audit` runs explicit dependency audits for a project package. [Dependency audit](docs/dependency-audit.md)
- `tempest-http` runs `.http` and `.rest` request files with environments and history. [HTTP client](docs/http-client.md)
- `tempest-frameworks` resolves which framework applies to a file. [Framework mapping](docs/framework-mapping.md)
- `tempest-scaffold` generates new projects from official templates. [Project scaffold](docs/project-scaffold.md)
- `tempest-cssmodules` extracts CSS Modules exports for completion and definition lookup. [CSS Modules core](docs/css-modules.md)
- `tempest-langlevel` resolves JavaScript language levels from project settings and folder overrides. [JavaScript language level](docs/language-level.md)
- `tempest-docker` connects to Docker engines and manages containers, images, and logs. [Docker core](docs/docker.md)
- `tempest-interpreter` runs Node tooling through local, Docker, and SSH interpreters. [Remote interpreters](docs/remote-interpreters.md)
- `tempest-preview` serves local project files with live reload. [Preview server](docs/preview-server.md)
- `tempest-runany` suggests and runs project scripts, configurations, and shell commands. [Run Anything core](docs/run-anything.md)
- `tempest-db` manages database sources, query consoles, editable grids, transfer and schema models. [Database tools core](docs/database-tools.md)
- `tempest-plugins` discovers, validates and supervises out-of-process plugins. [Plugin host core](docs/plugins.md)

Major dependencies include GPUI/gpui-component (Apache-2.0), Ropey (MIT),
tree-sitter and its JS/TS/JSON grammars (MIT), Tokio (MIT), ureq
(MIT OR Apache-2.0), rustls (Apache-2.0 OR ISC OR MIT), and nodejs-semver
(Apache-2.0).
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) records bundled assets and the
narrow approved transitive licence exceptions. Dependency licences remain their
own. No Zed GPL editor source is included.
