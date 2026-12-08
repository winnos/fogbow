<h1 align="center"><img src="crates/fogbow-ui/assets/brand/fogbow-app-icon.svg" width="56" valign="middle" alt=""> Fogbow</h1>
<p align="center">
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat" alt="License MIT OR Apache-2.0"></a>
  <img src="https://img.shields.io/badge/platform-macOS-555555?style=flat" alt="Platform macOS">
  <img src="https://img.shields.io/badge/Rust-1.90%2B-orange?style=flat" alt="Rust 1.90 or newer">
  <img src="https://img.shields.io/badge/status-pre--release-yellow?style=flat" alt="Status pre-release">
</p>
<!-- Add stars, downloads and community badges after launch. -->
<p align="center">A native macOS code editor, built in Rust.</p>
<p align="center">
  <a href="#features">Features</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#contributing">Contributing</a> ·
  <a href="#license">License</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.png">
  <img src="docs/images/hero-light.png" alt="Fogbow editing a TypeScript file, with the project tree, a type error hover and the problem counter">
</picture>

Open a project folder to edit code, search files and review Git changes in one window.
Run project scripts, debug JavaScript and inspect test results without leaving the workbench.

<details>
<summary>More screenshots</summary>

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/completion-dark.png">
        <img src="docs/images/completion-light.png" alt="TypeScript completion list and function signature in the editor">
      </picture><br>
      TypeScript completion and signature help
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/debugger-dark.png">
        <img src="docs/images/debugger-light.png" alt="Debugger paused at a breakpoint">
      </picture><br>
      Debugger paused at a breakpoint
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/tests-dark.png">
        <img src="docs/images/tests-light.png" alt="Tests window with a tree of test results">
      </picture><br>
      Test results in the workbench
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/git-dark.png">
        <img src="docs/images/git-light.png" alt="Git commit window showing changed files">
      </picture><br>
      Git changes and commit controls
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
        <img src="docs/images/search-light.png" alt="Search Everywhere results over the editor">
      </picture><br>
      Search Everywhere
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/vue-dark.png">
        <img src="docs/images/vue-light.png" alt="Completion suggestions in a Vue single-file component">
      </picture><br>
      Vue template completion
    </td>
  </tr>
</table>

</details>

## Features

### Editor

- **Editing** with tabs, split panes, multiple carets, rectangular selection and grouped undo.
- **Code layout** with soft wrap, folding, indent guides and sticky lines.
- **Saving** with Save All, unsaved-change prompts and disk conflict handling. Saves use the LF or CRLF format detected from the file's first newline; mixed line endings become uniform on save.
- **Large files** remain editable in a dedicated mode above 20,000,000 bytes, up to 256,000,000 bytes.

[Editor settings](docs/settings.md) · [Code folding](docs/code-folding.md) · [File saving](docs/file-saving.md)

### Language intelligence

Language features vary by file type and available tools.

- **TypeScript, JavaScript, TSX and JSX** get diagnostics, completion, auto-imports, signature help and symbol navigation with the TypeScript language server.
- **Python** supports project interpreter selection, basedpyright navigation and diagnostics, and Ruff linting and formatting.
- **Rust** gets completion, navigation and diagnostics with rust-analyzer in trusted folders.
- **JSON, JSONC and JSON5** get dialect-aware diagnostics and offline schema validation and completion.
- **TOML, YAML and Markdown** support syntax highlighting, folding, Structure, breadcrumbs and language-specific comments.
- **CSS, SCSS, Less and HTML** have syntax highlighting and support for separate stylesheet and HTML servers. Tailwind CSS has its own server for class completion and hover.
- **Vue, Angular and Svelte** have framework-specific language features. Install the appropriate project-local tools and trust the project to enable the framework servers.

[Language features](docs/language-features.md) · [Framework server setup](docs/language-features.md#framework-language-servers) · [JSON](docs/json.md)

### Navigation and search

- **Jump to files and symbols** with Go to File, Search Everywhere, File Structure and workspace symbol search.
- **Move through code** with breadcrumbs, the Navigation Bar, Back/Forward and call hierarchy.
- **Find and replace** in a selection, a file or the project, with regular expressions and a project replacement preview. Inspect references with Find Usages.
- **Named scopes** filter Find in Files…, Replace in Files…, Find Usages, Project Errors and TODO. Create project scopes in Settings.
- **Keep your place** with Recent Locations, bookmarks with mnemonics and descriptions, and an index of TODO comments.

[Navigation](docs/language-features.md#call-hierarchy-and-recent-locations) · [Find and replace](docs/find-and-replace.md) · [Project search](docs/project-search.md) · [Bookmarks](docs/bookmarks.md) · [TODO index](docs/todo-index.md)

### Refactoring and code generation

- **Refactor code** with project-wide rename, extract and inline actions, and supported React component refactorings.
- **Review changes** in a diff before applying supported multi-file edits. Update imports when moving project files with a ready TypeScript server.
- **Generate code** with constructors, interface implementations, test skeletons, postfix templates and Emmet.
- **Format and lint** with project-local Prettier, ESLint and Stylelint and configurable actions on save.

[Refactoring and intentions](docs/language-features.md#refactoring-and-intentions) · [Code generation](docs/language-features.md#generate) · [Emmet](docs/emmet.md) · [Formatting and linting](docs/format-and-lint.md)

### Run, debug, test and coverage

- **Run scripts** and saved configurations in trusted projects with streamed output and controls to stop or rerun.
- **Debug JavaScript** with js-debug for Node.js and supported Chrome and Edge launches. Inspect breakpoints, stack frames, variables, watches and inline values.
- **Run tests** from the gutter in recognized test files, then browse results and output and rerun tests in the Tests window. Debugging works with Jest, Vitest, Mocha and Playwright; Karma and Cypress runs have no debugger support.
- **Inspect coverage** for Jest, Vitest and Mocha in the Coverage window and editor gutter.
- **Run Python** scripts and modules, debug with debugpy and run tests with pytest.
- **Run Cargo** targets and tests from the workbench. Native Rust debugging and Cargo test coverage are unavailable.

[Run scripts](docs/run-scripts.md) · [Debugger](docs/debugger.md) · [Tests and coverage](docs/test-runner.md)

### Git

- **Review changes** with editor gutter markers, hunk actions and unified or side-by-side diffs.
- **Prepare commits** by staging files, hunks or lines, then commit or amend from the workbench.
- **Manage branches** by checking out or creating branches and resolving conflicts. Fetch, Pull, Push and Update Project can be cancelled.
- **Inspect history** with the commit log, revision diffs, blame and stashes. Recover edits through Local History.

[Git workflows](docs/git-core.md) · [Local History](docs/local-history.md)

### Tool windows and workbench

- **Arrange tool windows** such as Project, Problems, Terminal, npm Scripts and Services in dock slots.
- **Adjust the workspace** with Squall Dark and Light and per-project view modes. Use Quick Switch to change the theme or open the keymap for editing.
- **Work in context** with scratch files and Code Vision counts for usages and implementations where supported.
- **Use the status bar** to prevent idle sleep with Keep Awake, reach Terminals and Run, inspect listening ports and background tasks, and see Agent Chat activity. Choose which items to show and use the overflow menu when space is tight.
- **Chat with an agent** in a trusted folder. Attach files or a selection, review tool requests and proposed edits, and reopen saved chats.

[Workbench and settings](docs/settings.md) · [Code Vision](docs/language-features.md#code-vision) · [Status-bar items](docs/status-bar-items.md) · [Agent Chat](docs/agent-chat.md)

### Power Save

- **Toggle per project** from the File menu, Command Palette or status bar.
- **Pause background work** such as automatic completion, inlay hints and usage highlighting. The outline still refreshes on save.
- **Keep manual actions** such as completion and Go to Definition. The TypeScript server continues analyzing edits.

[Power Save Mode](docs/language-features.md#power-save-mode)

### Vietnamese and Telex input

- **Compose in the editor** through the native macOS input method, with marked-text updates and commits.
- **Use composition-aware fields** such as Quick Switch, Tests search and the Debug console. Synthetic preedit checks also cover the completion popup.
- **Input verification** covers unit tests and synthetic marked-text scenes. Live physical-key and candidate-window checks with Telex and Gõ Nhanh are pending.

[Quick Switch](docs/settings.md#quick-switch) · [Tests](docs/test-runner.md) · [Debug console](docs/debugger.md) · [Visual review](docs/visual-review.md)

## Getting started

**Requirements.** macOS with Xcode and its Metal toolchain, Rust 1.90 or newer, and Python 3.10+ for scripts. The TypeScript server and fixtures need npm and Node.js 22.22.2 or later on the 22 line, or 24+. Development is verified on Apple silicon. Intel Macs are unverified.

**Build and run** from the repository root. To open your own project, run
`cargo build --release -p fogbow`, then `target/release/fogbow /absolute/path/to/project`.
The commands below use the TypeScript fixture to check language-server setup.

```sh
fixtures/ts-sample/prepare.sh
cargo build --release -p fogbow
target/release/fogbow fixtures/ts-sample
```

**Bundle Fogbow.app** with `scripts/bundle-app.sh`. The default output is `target/release/bundle/Fogbow.app`.

**TypeScript fixture check.** Choose **Trust** for the fixture and open `src/session/store.ts`. Look for the red underline on line 22 and **TypeScript 5.9.3** with the ready dot in the status bar.

See [Getting started](docs/getting-started.md) for bundle launch commands, project tooling and troubleshooting.

If you have an existing installation under the former name, see [Rename and data migration](docs/rename-migration.md).

## Documentation

| Area | Guide | What it covers |
| --- | --- | --- |
| Editing | [Code folding](docs/code-folding.md) | Fold controls, shortcuts and behavior during edits |
| Editing | [File saving](docs/file-saving.md) | Disk conflicts, encoding and line endings |
| Editing | [Find and replace](docs/find-and-replace.md) | Search Everywhere, in-file search, usages and replacement |
| Editing | [Project search](docs/project-search.md) | Project-wide text search and replacement previews |
| Editing | [Bookmarks](docs/bookmarks.md) | Line and file bookmarks, mnemonics and descriptions |
| Editing | [TODO index](docs/todo-index.md) | Comment markers and the TODO tool window |
| Languages and frameworks | [Language features](docs/language-features.md) | Language servers, navigation, refactoring and Power Save |
| Languages and frameworks | [Python](docs/language-features.md#python) | Interpreter selection, basedpyright and [Ruff](docs/format-and-lint.md#ruff) |
| Languages and frameworks | [Rust](docs/language-features.md#rust) | rust-analyzer setup and editing in Cargo projects |
| Languages and frameworks | [JSON](docs/json.md) | Dialects, schema resolution and diagnostics |
| Languages and frameworks | [Emmet](docs/emmet.md) | Abbreviation expansion in HTML, JSX and CSS |
| Languages and frameworks | [Framework mapping](docs/framework-mapping.md) | Framework detection and per-folder rules |
| Languages and frameworks | [Alias resolution](docs/alias-resolution.md) | TypeScript and bundler import aliases |
| Languages and frameworks | [Formatting and linting](docs/format-and-lint.md) | Project tools, code style and actions on save |
| Run/debug/test | [Run scripts](docs/run-scripts.md) | npm scripts, run configurations and process controls |
| Run/debug/test | [Debugger](docs/debugger.md) | js-debug setup, breakpoints and inspection |
| Run/debug/test | [Test runner](docs/test-runner.md) | Runner setup, test results and coverage |
| Run/debug/test | [Python configurations](docs/run-scripts.md#python-configurations) | Script and module runs, [debugpy](docs/debugger.md#python-adapter) and [pytest](docs/test-runner.md#pytest) |
| Run/debug/test | [Cargo targets](docs/run-scripts.md#cargo) | Run configurations, gutter actions and [Cargo tests](docs/test-runner.md#cargo) |
| Git and history | [Git](docs/git-core.md) | Diffs, commits, branch operations and history |
| Git and history | [Local History](docs/local-history.md) | Revision retention, comparison and recovery |
| Configuration | [Getting started](docs/getting-started.md) | Source builds, bundling and language-server setup |
| Configuration | [Settings and key bindings](docs/settings.md) | EditorConfig, keymaps and workbench settings |
| Configuration | [File Watchers](docs/file-watchers.md) | Rules, trust and tool output |
| Configuration | [Named scopes](docs/scopes.md) | File sets for search, usages, problems and TODO |
| Configuration | [npm version hints](docs/npm-version-hints.md) | Dependency metadata, cache and registry consent |
| Configuration | [Dependency audit](docs/dependency-audit.md) | Explicit package audits, findings and remediation |
| Workbench | [Status-bar items](docs/status-bar-items.md) | Keep Awake, terminals, ports, background tasks and overflow |
| Workbench | [Agent Chat](docs/agent-chat.md) | Agent setup, context, permissions and saved sessions |
| Backend libraries | [Process and PTY](docs/process-and-pty.md) | Process execution, terminal I/O and cancellation |
| Backend libraries | [Run Anything core](docs/run-anything.md) | Runnable suggestions, execution and history APIs |
| Backend libraries | [CSS Modules](docs/css-modules.md) | Class-name completion and definition lookup |
| Backend libraries | [JavaScript language level](docs/language-level.md) | Project defaults and folder overrides |
| Backend libraries | [Database tools](docs/database-tools.md) | Drivers, queries and data transfer |
| Backend libraries | [HTTP client](docs/http-client.md) | Request files, environments and transport |
| Backend libraries | [Plugins](docs/plugins.md) | Manifests, capabilities and process supervision |
| Backend libraries | [Remote interpreters](docs/remote-interpreters.md) | Node execution over SSH |
| Backend libraries | [Preview server](docs/preview-server.md) | Local file serving and live reload |
| Backend libraries | [Project scaffold](docs/project-scaffold.md) | npm templates and project generation |

| Maintainer records |
| --- |
| [Performance measurements](docs/performance-measurement.md) |
| [Visual review](docs/visual-review.md) |
| [Toolchain prerequisites](docs/toolchain-prerequisites.md) |
| [GPUI license](docs/gpui-license-probe.md) |
| [GPUI platform license](docs/gpui-platform-license-probe.md) |
| [Native menus](docs/gpui-native-menu-probe.md) |
| [GPUI platform probes](docs/gpui-spike-probes.md) |
| [Theme schema](docs/theme-schema-boundary-probe.md) |

## Project status

Fogbow 0.1.0 is a macOS-only pre-release. It is built from source. Binary releases are unavailable.

CSS Modules, JavaScript language level, database tools, the HTTP client, plugins, remote interpreters, the preview server and project scaffolding are backend libraries without a desktop UI yet.

Use the Run selector and Run tool window for desktop command runs. The Run Anything library exposes suggestions and history to API callers.

Documented follow-ups include rename and form checks for Angular templates and refactoring and formatting for Svelte. [Angular scope](docs/language-features.md#angular) · [Svelte scope](docs/language-features.md#svelte)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for build and test commands, screenshot review, input handling and the clean-room policy.
See [AGENTS.md](AGENTS.md) for repository rules and agent workflows.

## License

Fogbow is licensed under the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option.
[Third-party notices](THIRD-PARTY-NOTICES.md) record the licenses of dependencies and bundled assets.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Fogbow by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Acknowledgements

- **GPUI** (`gpui-pre` and `gpui-pre-platform`), **gpui-component** and **alacritty_terminal** are Apache-2.0.
- **Tree-sitter** (including its bundled grammars) and **Tokio** are MIT. Fogbow depends directly on **Ropey** 1.x (MIT).
- **IBM Plex Mono** is SIL OFL-1.1. Bundled **Lucide** icons carry ISC and MIT notices.

[Third-party notices](THIRD-PARTY-NOTICES.md) · [Bundled assets](crates/fogbow-ui/assets/README.md)
