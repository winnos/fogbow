# Getting started

Tempest is built from source. Run the commands in this guide from the
repository root unless a step directs you to your own project.

## Requirements

- macOS and Xcode with the Metal toolchain available. Apple silicon is the
  verified development platform. Intel Macs are unverified.
- Stable Rust 1.90 or newer and Cargo.
- Node.js and npm for the TypeScript language server and fixture setup. Use
  Node.js 22.22.2 or later on the 22 line, or 24+.
- Python 3.10+ for fixture generation, bundling and diagnostic scripts.

Check that `xcrun -sdk macosx metal --version` works before building. The
[toolchain record](toolchain-prerequisites.md) describes the development host.

## Build and run

```sh
fixtures/ts-sample/prepare.sh
cargo build --release -p tempest
target/release/tempest fixtures/ts-sample
```

The fixture preparation script installs npm packages locally with lifecycle
scripts disabled. These include `typescript-language-server` 6.1.0 and
TypeScript 5.9.3. The script also prepares the ESLint fixtures and generates
ignored performance and stress files. Package downloads may need network
access.

To try the fixture without editing the checkout, prepare it and open a copy
in a temporary folder. The example uses a path with spaces and Vietnamese
characters.

```sh
fixtures/ts-sample/prepare.sh
TEMPEST_COPY="$(mktemp -d '/tmp/Dự án thử Tempest.XXXXXX')"
cp -R fixtures/ts-sample "$TEMPEST_COPY/ts-sample"
target/release/tempest "$TEMPEST_COPY/ts-sample"
```

On first open, choose **Trust** for this known fixture. Expand the Project
tree and open `src/session/store.ts`. The intentional type error on line 22
should be underlined in red. The status bar should show **TypeScript 5.9.3**
with the ready dot.

For a debug build and workspace tests, see the commands under
[Build and test in CONTRIBUTING.md](../CONTRIBUTING.md#build-and-test).

## Tempest.app

```sh
scripts/bundle-app.sh
```

The script builds the release executable and puts `Tempest.app` in
`release/bundle/` under Cargo's target directory, typically
`target/release/bundle/Tempest.app`. It takes the minimum macOS version from
the executable, adds the app icon and signs the bundle ad hoc for local
use. macOS may quarantine a copy downloaded from elsewhere. The unbundled
executable uses a generic Dock icon.

Use `scripts/bundle-app.sh --binary target/release/tempest` to reuse an
existing build. Use `--out <directory>` to put the bundle in another existing
directory.

Double-click the bundle in Finder or open a project folder from the terminal.
`open -a` works while Tempest is running or quit. If Tempest is busy, it
switches to the latest requested folder when it can.

```sh
open -a "$PWD/target/release/bundle/Tempest.app" "$PWD/fixtures/ts-sample"
```

To pass the project as a command-line argument, quit Tempest first. Pass an
absolute folder path because the bundle starts with `/` as its working
directory.

```sh
open "$PWD/target/release/bundle/Tempest.app" --args /absolute/path/to/project
```

Finder and the Dock start the app with `PATH=/usr/bin:/bin:/usr/sbin:/sbin`.
The language server needs Node.js on the app's PATH. When the trusted
project has no local TypeScript language server, the app also looks for
`typescript-language-server` on PATH. A missing Node.js executable on the
app's PATH can cause the status bar to report **TypeScript server not found —
npm i -g typescript-language-server typescript**. Quit Tempest and launch it
with `open` from a terminal that has the tools on PATH. Run, Test and Debug
resolve PATH through your login shell.

For language-server features in Rust projects, install rust-analyzer with
`rustup component add rust-analyzer`.

## Folder trust and the language server

**Don't Trust** is the default choice and Tempest asks again the next time
you open the folder. **Trust** saves your approval for the canonical folder
path. Tempest checks a trusted project's local TypeScript server first, then
looks on PATH. The server may use the project's TypeScript.

An untrusted folder can use a PATH server whose resolved executable is
outside the project. Tempest passes an explicit path to TypeScript outside
the project, normally from the install next to the server. It can also use
an explicitly configured external TypeScript SDK. It resolves Node.js to an
absolute executable outside the folder, starts the server in an external
working directory, keeps only canonical PATH directories outside the folder,
and removes `NODE_OPTIONS` and `NODE_PATH`. The session becomes ready after
the server confirms the forced TypeScript version and the `user-setting`
source. If the required tools are missing, editing still works with TypeScript
language support off.

For example, the fixture can supply external tools when opening a different
folder.

```sh
PATH="$PWD/fixtures/ts-sample/node_modules/.bin:$PATH" target/release/tempest /path/to/project
```

Trust controls how Tempest chooses its server and TypeScript tools. Those
tools run without a sandbox and may execute project code. Trust folders
whose code you would run yourself.

Folder trust also controls whether Tempest reads project import aliases,
`.npmrc` files and File Watcher rules, and whether it launches watcher tools.
Registry access requires a separate opt-in.
[Alias resolution](alias-resolution.md) · [npm network policy](npm-version-hints.md) · [File Watchers](file-watchers.md)

### Use your own project

In a trusted project, install TypeScript and its server locally or put an
existing installation's `node_modules/.bin` on PATH before launching Tempest.
You manage the server installation yourself.

```sh
npm install --save-dev typescript-language-server@6.1.0 typescript@5.9.3
```

For other languages, see the setup for [CSS and HTML](language-features.md#css-and-html-language-servers),
[Tailwind CSS](language-features.md#tailwind-css) and
[Vue, Angular and Svelte](language-features.md#framework-language-servers).

### Restart the server

Tempest retries once after most server crashes. Use **Restart Language
Server** from the Command Palette to start a new session and attach open
documents with their current text, including unsaved edits. For memory
settings and out-of-memory recovery, see [TypeScript server memory](language-features.md#typescript-server-memory).

The default TypeScript server heap limit is 4096 MB. A positive integer in
`TEMPEST_TSSERVER_MAX_MEMORY_MB` at launch overrides the configured heap
limit. Zero and invalid values are ignored. The limit applies to the Node.js
heap. Total resident memory includes other allocations and processes.

## Large projects and measurements

Tempest loads project directories off the UI thread as needed and renders
visible tree rows. Text shaping and syntax queries focus on the viewport.
Lines longer than 10,000 bytes use segments that respect grapheme boundaries.

Files above 20,000,000 bytes open in editable large-file mode, with syntax
highlighting and document language features off. The status bar shows the
mode. Tempest refuses files above 256,000,000 bytes before reading their
contents. Both limits use decimal bytes.

To prepare the large project fixture and run native performance measurements:

```sh
fixtures/ts-sample/prepare.sh
scripts/prepare-large.sh
cargo build --release -p tempest
scripts/perf.sh final
```

The preparation script downloads and verifies the pinned TypeScript v5.9.3
repository under ignored `fixtures/large/`. Measure on an idle Mac with a
stable main display and Tempest in the foreground. Wait for other builds
and captures to finish. Use the same release binary and a fresh label for
each of three comparison runs. The runner warms up each scenario and reports
the second run, saves logs and machine context under `target/perf/<label>/`,
and exits with an error when a limit is missed.

The [measurement guide](performance-measurement.md) records the procedure,
current results, known limits and separate physical-key measurements.
The numerical limits are in [the performance targets](../scripts/perf-targets.txt).

## Squall and diagnostics

Squall is Tempest's theme system. The themes live in
[`crates/tempest-ui/theme/`](../crates/tempest-ui/theme/). The UI reads typed
tokens through an adapter. Add new visual values to both themes and the
schema. See [the asset manifest](../crates/tempest-ui/assets/README.md) for
font and icon provenance and [the contribution guide](../CONTRIBUTING.md#screenshots-and-input)
for scene and input checks.

After a release build, `scripts/shots.sh my-change main completion-doc`
uses the prepared `fixtures/ts-sample` fixture to capture those scenes in
Squall Dark and Squall Light under `target/shots/my-change/`. Use a fresh
label for each run. See the [visual review](visual-review.md) for full-set
captures and the separate live menu, input method, tooltip and scrolling checks.

| Environment variable | Effect |
| --- | --- |
| `TEMPEST_MEASURE=1` | Prints measurement blocks to stderr at quit, covering submission latency, frames, startup, files, resident memory and directory listings. Presented timing is reported as `n/a`. |
| `TEMPEST_INPUT_LOG=1` | Logs native input and IME events. Use disposable text. |
| `TEMPEST_LSP_LOG=/absolute/path.jsonl` | Saves a language-server protocol trace that may contain project text and paths. |
| `TEMPEST_APPEARANCE=dark` or `light` | Overrides the theme for diagnostics. |
| `TEMPEST_SCENE=<name>` | Arranges a screenshot or performance scene. Use `target/release/tempest --list-scenes` to list the names. |
| `TEMPEST_PROFILE=1` | Adds detailed row tracing to measurement mode. Leave it unset for acceptance runs. |
| `TEMPEST_PROCESS_START_NS` | Internal startup timestamp supplied by the measurement runner. |
