# TODO index

`tempest-todo` finds markers in source comments and groups them by file or
pattern. The built-in regexes match `TODO` and `FIXME` as whole words,
case-insensitively. Callers can add named regexes with their own case flag.
The first match on a comment line wins, with pattern order breaking ties.
Consecutive, more-indented comment lines without a marker extend the item
until a blank comment line, a gap or a line with insufficient indentation.
[Public exports](../crates/tempest-todo/src/lib.rs)

## Comment rules

| File types | Comment syntax |
|---|---|
| `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts` | `//`, `/* … */`. Quoted strings, regex literals and template text are skipped. Code inside template interpolations is scanned. |
| `.css` | `/* … */` |
| `.scss`, `.less` | `//`, `/* … */` |
| `.jsonc`, `tsconfig*.json`, `jsconfig*.json` | `//`, `/* … */` |
| `.yml`, `.yaml`, `.toml`, `.sh`, `.bash`, `.zsh`, `.env` files, `Dockerfile`, `Makefile` | `#`. An unescaped newline ends a quoted span. Filenames starting with `.env` also use this rule. |
| `.md`, `.mdx` | `<!-- … -->` |
| `.html`, `.vue`, `.svelte`, `.astro` | `<!-- … -->` in markup. `<script>` regions use the JavaScript rules, and `<style>` regions use CSS rules or SCSS/Less rules when `lang` says `scss` or `less`. |

Plain JSON and unlisted types are skipped. The JavaScript lexer uses the previous
significant token to distinguish regex literals from division. Ambiguous syntax
and shell heredocs can affect comment detection.
[File types](../crates/tempest-todo/src/language.rs) · [Comment lexer](../crates/tempest-todo/src/lexer.rs)

## Project scans and updates

The initial scan follows project `.gitignore` rules and skips `.git`,
`node_modules`, symlinks, files over 1 MiB, files containing NUL bytes and
invalid UTF-8. File read errors skip the affected file and are available from
`TodoIndex::unreadable_files()` until the file is read successfully or removed.
A watcher `Changes` batch rescans `Changed` paths and drops
`Removed` paths. A `Rescan`, including one triggered by a directory move
or removal, rebuilds the index. `scan_text` also accepts
caller-provided text, with zero-based line and byte-column positions.
The index stays in memory. Scanning requires no folder trust and makes no
network requests. [Project index](../crates/tempest-todo/src/index.rs)

## TODO tool window

Open **View → Tool Windows → TODO** or click TODO in the tool window stripe.
The bottom dock groups markers by project-relative file path, with counts and
disclosure arrows. Choose **Project** for all markers, **Current File** for
the active editor, or **Changed Files** for files in Git status. The last tab
appears when a Git repository is available. Choose **Scope…** to pick a named
scope. Use the arrow keys to move between rows and expand or collapse a file.
Press Enter or double-click a marker to jump to its location. [Named scopes](scopes.md#where-to-choose-a-scope)

The project scan starts on the first open. Saving updates that file immediately,
and external changes update the list through the Project tree watcher. Power
Save Mode shows the last results and queues updates until analysis resumes.
