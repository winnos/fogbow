# Named scopes

A scope names a set of project files. Open **Settings → Scopes** to manage the
list. Choose **Add** or **Duplicate**, edit the name and pattern, then choose
**Apply** to save. Use **Remove** to delete a user scope. The name and pattern
fields accept Gõ Nhanh and Telex composition. The preview counts matching
files after a short pause, once the edit commits. It uses the Quick Open index
when available and walks the canonical project root otherwise.
Built-in scopes are read-only.

## Pattern language

Combine globs with `!` for negation, `&&` for intersection and `||` for union,
in that order of precedence. Use parentheses to group expressions and double
quotes around a glob containing spaces or operator characters. A glob supports
`*` and `?` within one path segment, `**` across segments, character classes and
brace alternatives.

Matching is case-sensitive and normalizes patterns and paths to Unicode NFC.
Patterns match files using project-relative paths with `/` separators.

<!-- scope-pattern-examples -->
- `main.ts` matches that file name at any depth.
- `src/main.ts` and `/src/main.ts` both match a path anchored at the project root.
- `src/` matches files anywhere under the root's **src** directory.
- `src/*.ts` matches TypeScript files directly in **src**.
- `src/**/*.ts && !**/*.test.ts` matches TypeScript files anywhere under **src**, excluding test-named files.
- `docs/** || *.md` matches files under **docs** or Markdown files anywhere in the project.
- `(a || b) && "a && (b)!"` groups the two alternatives before intersecting them with a quoted file name.
- `tiếng/**` matches files under **tiếng**, including paths whose accents are stored in decomposed form.
- `*.test.* || *.spec.* || *.cy.* || **/__tests__/** || **/test/** || **/tests/**` is the read-only Tests pattern.
<!-- /scope-pattern-examples -->

An invalid pattern shows `Column N:` followed by the error in Settings. Columns
count characters from 1. A saved scope with an invalid pattern stays in the
list so you can repair it. Its picker row is disabled.

## Built-in scopes

| Scope | Files included |
| --- | --- |
| Project Files | The current tool's project-wide file set. |
| Open Files | Project files open in editor tabs. |
| Current File | The active editor file if it is in the project. |
| Changed Files | Files with changes in Git working-tree status, including untracked files and rename destinations. Available once the repository is ready. |
| Tests | Files with conventional test names or inside the directories named in the [Tests pattern](#pattern-language). |

Tests uses file names and paths. A custom Cypress `specPattern` can select files
outside this convention, and a `test/` directory can contain fixtures that the
scope also includes.

## Project configuration

Tempest stores user scopes in `.tempest/scopes.json` at the project root, as
JSON with comments and trailing commas allowed. Each entry in the `scopes`
array has a `name` and a `pattern`. Names must be nonempty, unique and distinct
from the built-in names. Folder trust is unnecessary for reading or editing a
scope. Apply preserves untouched entries and their comments and asks you to
reload if the file changed on disk during editing.

```jsonc
{
  "scopes": [
    { "name": "Docs", "pattern": "docs/** || *.md" }
  ]
}
```

Commit the file to share every scope in it with your project. To keep your
scopes uncommitted, add `/.tempest/scopes.json` to the project root's `.gitignore`
before tracking the scopes file. Saving that file in Tempest reloads the scopes.
External edits to the ignored file are picked up on the next project rescan or
when you reopen the project.

## Where to choose a scope

Open the scope button in the tool's header. Type to filter the shared picker,
then select a built-in or user scope. The picker marks your current selection
and gives a reason for each unavailable row. **Edit Scopes…** opens Settings.

- **Find in Files and Replace in Project** use the scope together with the file masks and project ignore rules. **Directory…** is a separate choice for a project-relative directory. Each search takes a snapshot of the selected scope. [Find and replace](find-and-replace.md#find-in-files)
- **Find Usages** starts with **All places**. Choose a scope in the Find dock to filter the existing answer. **Show Usages** (⌘⌥F7) starts on **Project Files**. Press ⌘⌥F7 again to switch between **All places** and the popup session's last non-All places scope. Open the results in the Find dock to use the full picker. [Find Usages](find-and-replace.md#find-usages)
- **Problems → Project Errors** uses the scope as a display filter for file diagnostics. Diagnostics without a file stay visible and the underlying check runs as usual. [Problems](settings.md#terminal-and-dock-bindings)
- **TODO** keeps the Project, Current File and Changed Files buttons and adds **Scope…** for the other choices. [TODO tool window](todo-index.md#todo-tool-window)

When you rename a scope in Settings, active selections follow it. A deletion
or invalid pattern stops Find or Replace and shows an error. Find Usages,
Problems and TODO fall back to Project Files.

Code Vision and inspections have no file-set scope. File colours by scope,
Recently Viewed and Recently Changed scopes, per-scope local storage and a
full picker inside Show Usages are outside this release.

The `scope_match_100k_ms` row in `perf-find` budgets 50 ms for matching 100,000
synthetic paths. [Performance measurements](performance-measurement.md)
