# Getting started

Fogbow is a general-purpose code editor for macOS. Build it from source and
open a project folder. Run the commands in this guide from the repository root
unless a step directs you to your own project.

If you have an existing installation under the former name, read [Rename and
data migration](rename-migration.md) before opening Fogbow.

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

Build Fogbow and pass your project folder to the executable.

```sh
cargo build --release -p fogbow
target/release/fogbow /absolute/path/to/project
```

To check the TypeScript language server, use the sample project.

```sh
fixtures/ts-sample/prepare.sh
cargo build --release -p fogbow
target/release/fogbow fixtures/ts-sample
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
FOGBOW_COPY="$(mktemp -d '/tmp/Dự án thử Fogbow.XXXXXX')"
cp -R fixtures/ts-sample "$FOGBOW_COPY/ts-sample"
target/release/fogbow "$FOGBOW_COPY/ts-sample"
```

To check the TypeScript fixture, choose **Trust** when it first opens. Expand
the Project tree and open `src/session/store.ts`. The intentional type error
on line 22 should be underlined in red. The status bar should show
**TypeScript 5.9.3** with the ready dot.

For a debug build and workspace tests, see the commands under
[Build and test in CONTRIBUTING.md](../CONTRIBUTING.md#build-and-test).

## Fogbow.app

```sh
scripts/bundle-app.sh
```

The script builds the release executable and puts `Fogbow.app` in
`release/bundle/` under Cargo's target directory, typically
`target/release/bundle/Fogbow.app`. It takes the minimum macOS version from
the executable, adds the app icon and signs the bundle ad hoc for local
use. macOS may quarantine a copy downloaded from elsewhere. The unbundled
executable uses a generic Dock icon.

Use `scripts/bundle-app.sh --binary target/release/fogbow` to reuse an
existing build. Use `--out <directory>` to put the bundle in another existing
directory.

Double-click the bundle in Finder or open a project folder from the terminal.
`open -a` works while Fogbow is running or quit. If Fogbow is busy, it
switches to the latest requested folder when it can.

```sh
open -a "$PWD/target/release/bundle/Fogbow.app" "$PWD/fixtures/ts-sample"
```

To pass the project as a command-line argument, quit Fogbow first. Pass an
absolute folder path because the bundle starts with `/` as its working
directory.

```sh
open "$PWD/target/release/bundle/Fogbow.app" --args /absolute/path/to/project
```

Finder and the Dock start the app with `PATH=/usr/bin:/bin:/usr/sbin:/sbin`.
The TypeScript language server needs Node.js on the app's PATH. When a
trusted project has no local TypeScript language server, the app also looks for
`typescript-language-server` on PATH. A missing Node.js executable on the
app's PATH can cause the status bar to report **TypeScript server not found —
npm i -g typescript-language-server typescript** on tabs that
[show the TypeScript status widget](language-features.md#typescript-server-memory).
Quit Fogbow and launch it with `open` from a terminal that has the tools on
PATH. Run, Test and Debug resolve PATH through your login shell.

For language-server features in Rust projects, install rust-analyzer with
`rustup component add rust-analyzer`. See [Rust setup](language-features.md#rust)
for server discovery and folder trust.

## Clone a project

Choose **Clone Repository** on the welcome screen or **Clone Repository…**
from the Command Palette (⇧⌘P). After cloning, choose **Open** to go through
the usual folder trust flow. [Clone steps](git-core.md#clone)

<a name="folder-trust-and-the-language-server"></a>

## Folder trust and language tools

**Don't Trust** is the default choice and Fogbow asks again the next time
you open the folder. **Trust** saves your approval for the canonical folder
path. Folder trust controls which project tools Fogbow can run.

For JavaScript and TypeScript, Fogbow checks a trusted project's local
TypeScript server first, then looks on PATH. The server may use the project's
TypeScript.

An untrusted folder can use a PATH server whose resolved executable is
outside the project. Fogbow passes an explicit path to TypeScript outside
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
PATH="$PWD/fixtures/ts-sample/node_modules/.bin:$PATH" target/release/fogbow /path/to/project
```

The language servers and project tools Fogbow starts in a trusted folder run
without a sandbox and may execute project code. These tools include linters,
formatters, scripts and tests. When you use Git features, Git can use the
repository's configuration and run its hooks. Trust folders whose code you
would run yourself. Without trust, you can keep editing and some language tools
installed outside the folder can still run.

Folder trust also controls whether Fogbow reads project import aliases,
`.npmrc` files and File Watcher rules, and whether it launches watcher tools.
Registry access requires a separate opt-in.
[Alias resolution](alias-resolution.md) · [npm network policy](npm-version-hints.md) · [File Watchers](file-watchers.md)

<a name="use-your-own-project"></a>

### Set up language tools for your project

Choose the tools for the files you work with.

For JavaScript and TypeScript, install TypeScript and its server locally in a
trusted project or put an existing installation's `node_modules/.bin` on PATH
before launching Fogbow. You manage the server installation yourself.

```sh
npm install --save-dev typescript-language-server@6.1.0 typescript@5.9.3
```

See the setup for [CSS and HTML](language-features.md#css-and-html-language-servers),
[Tailwind CSS](language-features.md#tailwind-css) and
[Vue, Angular and Svelte](language-features.md#framework-language-servers).

- For Python, [select a project interpreter and set up basedpyright](language-features.md#python).
  See [Ruff](format-and-lint.md#ruff), [script and module runs](run-scripts.md#python-configurations),
  [debugpy](debugger.md#python-adapter) and [pytest](test-runner.md#pytest).
- For Rust, open a trusted Cargo project for rust-analyzer editing. See
  [Rust setup](language-features.md#rust), [Cargo targets](run-scripts.md#cargo)
  and [Cargo tests](test-runner.md#cargo).

<a name="restart-the-server"></a>

### Restart language servers

Fogbow retries once after most TypeScript server crashes. When the active tab
[shows the TypeScript status widget](language-features.md#typescript-server-memory),
use **Restart Language Server** from the Command Palette to restart the TypeScript
server and attach open documents with their current text, including unsaved
edits. See [TypeScript server memory](language-features.md#typescript-server-memory)
for eligible tabs, memory settings, and out-of-memory recovery.

Use the [Python interpreter menu](language-features.md#language-server) and
the [Rust status menu](language-features.md#rust) for their own restart actions.

The default TypeScript server heap limit is 4096 MB. A positive integer in
`FOGBOW_TSSERVER_MAX_MEMORY_MB` at launch overrides the configured heap
limit. Zero and invalid values are ignored. The limit applies to the Node.js
heap. Total resident memory includes other allocations and processes.

## Large projects and measurements

Fogbow loads project directories off the UI thread as needed and renders
visible tree rows. Text shaping and syntax queries focus on the viewport.
Lines longer than 10,000 bytes use segments that respect grapheme boundaries.

Files above 20,000,000 bytes open in editable large-file mode, with syntax
highlighting and document language features off. The status bar shows the
mode. Fogbow refuses files above 256,000,000 bytes before reading their
contents. Both limits use decimal bytes.

To prepare the large project fixture and run native performance measurements:

```sh
fixtures/ts-sample/prepare.sh
scripts/prepare-large.sh
cargo build --release -p fogbow
scripts/perf.sh final
```

The preparation script downloads and verifies the pinned TypeScript v5.9.3
repository under ignored `fixtures/large/`. Measure on an idle Mac with a
stable main display and Fogbow in the foreground. Wait for other builds
and captures to finish. Use the same release binary and a fresh label for
each of three comparison runs. The runner warms up each scenario and reports
the second run, saves logs and machine context under `target/perf/<label>/`,
and exits with an error when a limit is missed.

The [measurement guide](performance-measurement.md) records the procedure,
current results, known limits and separate physical-key measurements.
The numerical limits are in [the performance targets](../scripts/perf-targets.txt).

## Squall and diagnostics

Squall is Fogbow's theme system. The themes live in
[`crates/fogbow-ui/theme/`](../crates/fogbow-ui/theme/). The UI reads typed
tokens through an adapter. Add new visual values to both themes and the
schema. See [the asset manifest](../crates/fogbow-ui/assets/README.md) for
font and icon provenance and [the contribution guide](../CONTRIBUTING.md#screenshots-and-input)
for scene and input checks.

After a release build, `scripts/shots.sh my-change main completion-doc`
uses the prepared `fixtures/ts-sample` fixture to capture those scenes in
Squall Dark and Squall Light under `target/shots/my-change/`. Use a fresh
label for each run. See the [visual review](visual-review.md) for full-set
captures and the separate live menu, input method, tooltip and scrolling checks.

| Environment variable | Effect |
| --- | --- |
| `FOGBOW_MEASURE=1` | Prints measurement blocks to stderr at quit, covering submission latency, frames, startup, files, resident memory and directory listings. Presented timing is reported as `n/a`. |
| `FOGBOW_INPUT_LOG=1` | Logs native input and IME events. Use disposable text. |
| `FOGBOW_LSP_LOG=/absolute/path.jsonl` | Saves a language-server protocol trace that may contain project text and paths. |
| `FOGBOW_APPEARANCE=dark` or `light` | Overrides the theme for diagnostics. |
| `FOGBOW_SCENE=<name>` | Arranges a screenshot or performance scene. Use `target/release/fogbow --list-scenes` to list the names. |
| `FOGBOW_PROFILE=1` | Adds detailed row tracing to measurement mode. Leave it unset for acceptance runs. |
| `FOGBOW_PROCESS_START_NS` | Internal startup timestamp supplied by the measurement runner. |
