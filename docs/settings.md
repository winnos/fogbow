# Settings and key bindings

Fogbow reads two user-level files on macOS:

- `~/Library/Application Support/Fogbow/settings.json`
- `~/Library/Application Support/Fogbow/keymap.json`

For settings from an existing installation under the former name, see
[Rename and data migration](rename-migration.md).

Open **Settings…** with ⌘, to edit `settings.json`. Run **Keyboard Shortcuts**
from the Command Palette (⇧⌘P) to edit `keymap.json`; that action has no default
binding. Each action creates a commented default file if it is missing, then
opens it in a tab. An existing file is preserved.

Both files use JSONC: JSON with `//` and `/* … */` comments and trailing commas.
Property names and string values require double quotes. Settings use flat keys
such as `"editor.fontSize"`, rather than a nested `editor` object. There are no
project-level settings or keymap files.

See [language features](language-features.md) for completion, snippets, imports,
hover, signature help, symbols and problem navigation.

## Settings

Only the keys below are accepted. A file may contain any subset; omitted keys
use their defaults. For example:

```jsonc
{
  "theme": "system",
  "editor.fontSize": 16,
  "editor.lineHeight": 1.6,
  "editor.tabSize": 2,
  "editor.insertSpaces": true,
}
```

<!-- settings -->

| Setting | Default | Allowed values |
|---|---|---|
| `editor.completion.auto` | `true` | Boolean; show completions automatically while typing an identifier or after a trigger character |
| `editor.completion.delay` | `50` | Integer from 0 through 1000; milliseconds of idle typing before automatic completions are requested; trigger characters ignore it |
| `editor.usageHighlight` | `true` | Boolean; highlight the usages of the symbol under the caret |
| `editor.parameterHints.enabled` | `true` | Boolean; show signature help automatically while typing a call |
| `editor.hover.enabled` | `true` | Boolean; show documentation when the pointer rests on a symbol |
| `theme` | `"system"` | `"system"`, `"light"`, or `"dark"` |
| `editor.fontFamily` | `"IBM Plex Mono"` | Font family string; unavailable fonts fall back to bundled IBM Plex Mono |
| `editor.fontSize` | `13` | Integer from 10 through 32, in pixels |
| `editor.lineHeight` | `1.54` | Number from 1.0 through 2.0, multiplied by the editor font size |
| `editor.tabSize` | `4` | Integer from 1 through 16; indentation size and displayed tab width |
| `editor.insertSpaces` | `true` | Boolean; Tab inserts indentation spaces when true, a literal tab when false |
| `editor.camelHumps` | `false` | Boolean; word movement, word deletion and double-click stop inside camelCase, acronym, underscore and letter/digit runs |
| `editor.autoClosingBrackets` | `true` | Boolean; automatically close typed brackets |
| `editor.autoClosingQuotes` | `true` | Boolean; automatically close typed quotes using line text rules |
| `editor.autoSurround` | `true` | Boolean; wrap selected text with a typed bracket or quote |
| `editor.autoIndent` | `true` | Boolean; keep and adjust indentation on Enter and typed closing brackets |
| `typescript.tsdk` | `""` | Directory containing `tsserver.js`. An empty string selects TypeScript automatically. A missing project-relative SDK uses Automatic and warns in the TypeScript status tooltip. |
| `problems.projectErrors` | `true` | Run the TypeScript project check in trusted folders. |
| `eslint.enabled` | `true` | Run the project's ESLint in trusted JavaScript and TypeScript workspaces. |
| `prettier.enabled` | `true` | Use the project's Prettier for Reformat Code when the project declares it. |
| `actionsOnSave.optimizeImports` | `false` | Organize imports when saving with ⌘S. |
| `actionsOnSave.eslintFix` | `false` | Apply ESLint fixes when saving with ⌘S. |
| `actionsOnSave.reformat` | `false` | Reformat JavaScript and TypeScript with Prettier or the TypeScript formatter when saving with ⌘S. |
| `json.schemas` | `{}` | Ordered object of file globs mapped to absolute or `~/` schema paths, HTTP(S) URLs, or catalogue short names |
| `editor.breadcrumbs.enabled` | `true` | Show the symbol path beside the editor for supported languages |
| `editor.breadcrumbs.placement` | `"bottom"` | Place breadcrumbs below (`bottom`) or above (`top`) the editor |
| `editor.inlayHints.enabled` | `true` | Show inline hints in TypeScript, JavaScript and Rust |
| `editor.inlayHints.parameterNames` | `true` | Show parameter names beside literal arguments |
| `editor.inlayHints.variableTypes` | `false` | Show inferred variable types |
| `editor.inlayHints.returnTypes` | `true` | Show inferred function return types |
| `editor.inlayHints.enumValues` | `true` | Show inferred enum member values |
| `editor.indentGuides` | `true` | Show indentation guides and highlight the enclosing block |
| `editor.softWrap` | `false` | Wrap editor lines at the available width |
| `editor.softWrap.files` | `"*.md; *.markdown; *.txt; *.rst"` | Wrap matching file names by default. Separate globs with semicolons. |
| `editor.stickyLines.enabled` | `true` | Pin enclosing scope headers at the top of the editor while scrolling. |
| `editor.stickyLines.max` | `5` | Maximum number of pinned scope headers (1–10). |
| `localHistory.maxAgeDays` | `7` | Integer from 1 through 365, in days |
| `localHistory.maxSizeMB` | `256` | Integer from 16 through 4096, in MiB total for all projects |
| `clipboard.history.size` | `25` | Integer from 1 through 2000. Number of copied texts kept for Paste from History. |
| `clipboard.history.persist` | `false` | Boolean. Keep the clipboard history on disk between sessions. When false it stays in memory only. |
| `typescript.tsserver.maxMemory` | `4096` | TypeScript server heap limit in MB (0–65536). Use `0` for Auto. Restart the server to apply changes. |
| `codeStyle.quotes` | `"auto"` | `"auto"`, `"single"`, or `"double"`. Imports follow the same quote style. |
| `codeStyle.semicolons` | `"auto"` | `"auto"`, `"insert"`, or `"remove"`. Auto leaves existing semicolons alone. |
| `codeStyle.trailingCommas` | `"auto"` | `"auto"`, `"none"`, `"multiline"`, or `"all"`. |
| `codeStyle.spaceInsideBraces` | `true` | Boolean. Add spaces inside nonempty braces. |
| `codeStyle.spaceInsideBrackets` | `false` | Boolean. Add spaces inside nonempty brackets. |
| `codeStyle.typeOnlyImports` | `false` | Boolean. Prefer type-only auto-imports when a type is requested. |
| `codeStyle.importPathStyle` | `"shortest"` | `"shortest"`, `"relative"`, `"non-relative"`, or `"project-relative"`. |
| `git.annotate.inlineAuthor` | `false` | Boolean. Show the author, date and subject after the end of the caret line. |
| `editor.postfix.enabled` | `true` | Boolean. Offer postfix templates in JavaScript and TypeScript completion. |
| `editor.postfix.disabled` | `""` | String. Separate disabled template keys with semicolons, for example `"if;log"`. |
| `actionsOnSave.reformatWeb` | `false` | On ⌘S, reformat CSS, SCSS, Less, HTML, Vue and Svelte when Prettier or their language server is available, and Rust with rust-analyzer. |
| `tailwind.lint.unknownClass` | `"hint"` | Show hints for unknown Tailwind classes. Use `"off"` to disable the check. |
| `stylelint.enabled` | `true` | Run the project’s Stylelint automatically for CSS, SCSS and Less. |
| `actionsOnSave.stylelintFix` | `false` | Apply Stylelint fixes to CSS, SCSS and Less when saving with ⌘S. |
| `emmet.enabled` | `true` | Enable Emmet expansion in HTML, JSX, TSX, CSS, SCSS and Less. |
| `emmet.jsx` | `true` | Expand Emmet abbreviations with Tab in JSX and TSX. |
| `debugger.inlineValues` | `true` | Show variable values at the ends of lines while paused in the debugger. |
| `todo.patterns` | `[]` | Array of additional comment regexes. Each entry has a nonempty `pattern` string and a `caseSensitive` boolean. |
| `navigationBar.enabled` | `false` | Boolean. Show project, folders, file and symbols above the editor area. **View → Navigation Bar** updates this setting. |
| `editor.codeVision.enabled` | `true` | Show usage and implementation counts above JavaScript and TypeScript declarations. |
| `frameworks.vue.languageServer` | `true` | Start the Vue language server automatically in trusted folders. |
| `frameworks.angular.languageServer` | `true` | Start the Angular language server automatically in trusted folders. |
| `frameworks.svelte.languageServer` | `true` | Start the Svelte language server automatically in trusted folders. |
| `npm.checkRegistry` | `false` | Check the npm registry for newer dependency versions. |
| `statusBar.items.keepAwake` | `true` | Show Keep Awake in the status bar. |
| `statusBar.items.terminals` | `true` | Show Terminals in the status bar. |
| `statusBar.items.ports` | `true` | Show Ports in the status bar. |
| `statusBar.items.backgroundTasks` | `true` | Show Background Tasks in the status bar. |
| `keepAwake.mode` | `"off"` | Use `off` to allow idle sleep, `whileRunning` to prevent it during a run, test or debug session, or `on` to prevent it while Fogbow is open. |
| `python.condaEnvironmentPath` | `""` | Path to a conda environment for Python interpreter discovery. |
| `python.languageServer.enabled` | `true` | Start basedpyright in trusted Python projects. |
| `ruff.enabled` | `true` | Use Ruff for Python lint diagnostics. |
| `actionsOnSave.reformatPython` | `false` | Reformat Python with Ruff when saving with ⌘S. |
| `rust.analyzer.path` | `""` | Path to rust-analyzer. An empty string uses automatic discovery. |
| `rust.analyzer.arguments` | `""` | Arguments to pass to rust-analyzer, with shell-style quoting. |
| `rust.checkOnSave.command` | `"check"` | Use `"check"` or `"clippy"` for Rust diagnostics on save. |
| `rust.cargo.features` | `""` | Cargo feature names separated by spaces or commas. Use `all` on its own to enable all features. |
| `agents.default` | `"claude"` | Choose `claude`, `gemini`, `codex`, or `custom` for new chats. |
| `agents.claude.path` | `""` | Claude Code executable path. Leave empty for automatic discovery. |
| `agents.claude.permissionMode` | `"ask"` | Choose `ask` or `fullAccess` for new sessions. Ask mode cannot override the agent's own allow rules. |
| `agents.gemini.path` | `""` | Gemini CLI executable path. Leave empty for automatic discovery. |
| `agents.gemini.permissionMode` | `"ask"` | Choose `ask` or `fullAccess` for new sessions. Ask mode cannot override the agent's own allow rules. |
| `agents.codex.path` | `""` | Codex ACP adapter executable path. Leave empty for automatic discovery. |
| `agents.codex.permissionMode` | `"ask"` | Choose `ask` or `fullAccess` for new sessions. Ask mode cannot override the agent's own allow rules. |
| `agents.custom.command` | `""` | Executable path or command for the custom ACP agent. |
| `agents.custom.arguments` | `""` | Arguments for the custom ACP agent, with shell-style quoting. |
| `agents.custom.permissionMode` | `"ask"` | Choose `ask` or `fullAccess` for new sessions. Ask mode cannot override the agent's own allow rules. |
| `statusBar.items.agentChat` | `true` | Show Agent Chat in the status bar after a session starts. |
<!-- /settings -->

See [Status-bar items](status-bar-items.md#visibility-and-settings) for the
controls, overflow menu and per-item visibility settings.

Turning on `clipboard.history.persist` saves Paste from History entries in
`~/Library/Application Support/Fogbow/clipboard-history.json`, a per-user file
readable only by its owner. Turning the setting off deletes the file. Fogbow
skips clipboard items marked concealed or transient by their source app.

Migration keeps the old clipboard history file. To remove it, quit the old app
and delete the file under its former name, `~/Library/Application Support/Tempest/clipboard-history.json`.

Relative TypeScript SDK paths resolve inside the current project and require
a trusted folder, as do absolute paths to a project-local SDK. **Select TypeScript Version…**
updates `settings.json` and restarts the language server when the setting changes.
The Project choice appears when the project has a usable `tsserver.js`.

`theme` follows macOS appearance by default, including live appearance changes.
`light` and `dark` select the corresponding Squall theme. The diagnostic
`FOGBOW_APPEARANCE` override still takes precedence. Font preferences affect
editor text; the rest of the interface keeps its normal typography.

Zoom In (⌘=) and Zoom Out (⌘-) change only the editor font size, one pixel at a
time within 10–32. Actual Size (⌘0) restores the current `editor.fontSize` setting.
Zoom is session-only and writes nothing to `settings.json`; it does not zoom
the entire interface. EditorConfig may override indentation for an individual
file, as described below.

Use `json.schemas` to associate files with a schema. The first matching glob
wins, and a document's `$schema` takes precedence. Globs containing `/` match
the project-relative path. Other globs match the filename.

```jsonc
{
  "json.schemas": {
    "config/deployment.json": "~/schemas/deployment.schema.json",
    "*.manifest.json": "package",
  },
}
```

## Keymap

`keymap.json` is an array of entries containing exactly `key` and `action`:

```jsonc
[
  // Add a new binding; other keys for the action remain bound.
  { "key": "cmd-j", "action": "GoToFile" },
  // Remove every registry binding of this complete key sequence.
  { "key": "cmd-p", "action": null },
  // Two keystrokes separated by a space form a chord.
  { "key": "cmd-k cmd-s", "action": "KeyboardShortcuts" },
]
```

Use toolkit keystroke spelling: `cmd`, `ctrl`, `alt`, and `shift`, followed by
the key with hyphens, for example `cmd-shift-p`. A space separates chord strokes.
The defaults have one chord. Press `shift shift` to open Search Everywhere.
Entries apply in order over the defaults, and
the last entry for a complete key sequence wins. An additional key for an
action keeps its original default unless that key is removed with `null`.
Removing a user entry from the file restores the corresponding default on reload.

Action identifiers are case-sensitive and are listed in full below. There is
no `context` field: adding one rejects the file. Editing and movement actions can be rebound. All require editor focus; plain
caret actions require no composition, command caret actions commit composition
before moving, plain text actions require no composition and a writable document,
and command text actions commit composition before editing a writable document.
The rule belongs to the action, including when rebound. Pickers keep fixed editing
keys; the find bar keeps Enter, Shift-Enter, Tab, Shift-Tab and Escape fixed while
a field has focus. See [find and replace](find-and-replace.md) for their behaviour,
patterns and replacement templates. Write a symbol key with Shift as the shifted character (for example `cmd-|`).

Extra default bindings (the action table below shows the primary default):

| Action | Extra default |
|---|---|
| `MoveToLineStart` | `home` |
| `MoveToLineEnd` | `end` |
| `SelectToLineStart` | `shift-home` |
| `SelectToLineEnd` | `shift-end` |
| `DeleteLeft` | `shift-backspace` |
| `DeleteRight` | `shift-delete` |
| `DeleteWordLeft` | `alt-shift-backspace` |
| `InsertNewline` | `shift-enter` |

## Reload and errors

Startup reads both files before the first window. Saving either file applies
it without a restart after a 200 ms quiet period, including saves made by an
external editor using atomic replacement. Only `settings.json` and `keymap.json`
events in the app-support directory enter that debounce. Symlink targets outside
that directory are checked every second for a changed resolved target,
modification time, or size. Any detected change rereads both files; each valid
file applies independently. A missing target directory uses defaults and shows
a status note until the directory returns; polling continues and local reloads
remain active. Deleting a file while Fogbow is running restores that file's
defaults; a file missing at startup also uses defaults. `{}` is a valid default
settings file and `[]` is a valid default keymap.

An invalid, empty, comments-only, or partially written file is rejected as a
whole. Syntax errors, wrong types, out-of-range values, unknown settings keys,
unknown or duplicate keymap-entry fields, missing fields, unknown action names,
unparsable keystrokes, and keystrokes rejected by the toolkit all keep the
previous configuration. At startup, **previous means the defaults**. The status
bar reports the file, line, and message; fixing and saving the file applies it
and clears its error. If both files are invalid, the settings error is shown
first. Unrelated files such as `trust.json`, `trust.lock` and staging files do
not trigger a configuration reload.

## EditorConfig

For each opened file, Fogbow reads matching `.editorconfig` sections from its
directory up to the project root or a file with `root = true`. Nearer files and
later matching sections override earlier values. Section globs support `*`,
`**`, `?`, character classes such as `[ab]`, and alternatives such as `{ts,tsx}`.
Resolution uses the canonical file path, stays within the project root, and
applies in **untrusted folders too**. Fogbow resolves properties on open
and refreshes open files when you save `.editorconfig` or it changes on disk.

The five applied keys are:

| EditorConfig key | Effect |
|---|---|
| `indent_style` | `space` inserts indentation spaces; `tab` inserts a literal tab |
| `indent_size` | Integer indentation size from 1 through 16, or `tab` to use the displayed tab width |
| `tab_width` | Integer from 1 through 16 display columns per tab stop; defaults to numeric `indent_size` when supplied |
| `trim_trailing_whitespace` | `true` removes trailing whitespace on save; `false` preserves it |
| `insert_final_newline` | `true` adds a missing final newline to nonempty text; `false` removes terminal newlines |

See [Code style](#code-style) for JavaScript and TypeScript indentation
precedence. Other files use EditorConfig, then `editor.tabSize` and
`editor.insertSpaces`, then their defaults. A tab-width change rebuilds cached
long-line segments. Unknown keys and invalid values, including indentation sizes
and tab widths outside 1–16, are ignored and fall back to the setting.
`end_of_line`, `charset` and `max_line_length` are parsed and ignored. Cleanup is
one undo step and is skipped for read-only, invalid-UTF-8 and large-file
buffers. See [file saving](file-saving.md) for empty-file, newline and encoding
behavior.

## Action identifiers and default bindings

These are all identifiers recognized by the keymap, including contextual and
future actions. **Not built** actions remain unavailable even if assigned a
key. Built actions are enabled only when their current context permits them;
some require a selected file, a writable tab, history, or a ready server.
`Unbound` means there is no default key. ⌃ is Control, ⌥ is Option, ⇧ is Shift,
and ⌘ is Command; the table uses the JSON spelling accepted by `keymap.json`.

While a query picker is open, edit/clipboard actions target its query and
⌘P / ⇧⌘P can switch providers. Tab-switcher navigation remains live in its own popup.
Other commands, including Save, Close Tab and Quit, wait until the popup is
closed with Escape or a selection.

A binding for `OpenRecent` opens the toolbar project menu with Open Recent
expanded when recent projects are available.

The `RestartLanguageServer` command applies when the active tab
[shows the TypeScript status widget](language-features.md#typescript-server-memory).

<!-- actions -->

| Identifier | Title | Default key | Availability |
|---|---|---|---|
| `About` | About Fogbow | `Unbound` | Built |
| `Settings` | Settings… | `cmd-,` | Built |
| `Quit` | Quit Fogbow | `cmd-q` | Built |
| `NewFile` | New File | `cmd-n` | Built |
| `OpenFolder` | Open Folder… | `cmd-o` | Built |
| `OpenRecent` | Open Recent | `Unbound` | Built |
| `Save` | Save | `cmd-s` | Built |
| `SaveAll` | Save All | `alt-cmd-s` | Built |
| `CloseTab` | Close Tab | `cmd-w` | Built |
| `CloseWindow` | Close Window | `shift-cmd-w` | Built |
| `Undo` | Undo | `cmd-z` | Built |
| `Redo` | Redo | `shift-cmd-z` | Built |
| `Cut` | Cut | `cmd-x` | Built |
| `Copy` | Copy | `cmd-c` | Built |
| `Paste` | Paste | `cmd-v` | Built |
| `SelectAll` | Select All | `cmd-a` | Built |
| `MoveLeft` | Move Left | `left` | Built |
| `SelectLeft` | Select Left | `shift-left` | Built |
| `MoveRight` | Move Right | `right` | Built |
| `SelectRight` | Select Right | `shift-right` | Built |
| `MoveUp` | Move Up | `up` | Built |
| `SelectUp` | Select Up | `shift-up` | Built |
| `MoveDown` | Move Down | `down` | Built |
| `SelectDown` | Select Down | `shift-down` | Built |
| `MoveWordLeft` | Move Word Left | `alt-left` | Built |
| `SelectWordLeft` | Select Word Left | `alt-shift-left` | Built |
| `MoveWordRight` | Move Word Right | `alt-right` | Built |
| `SelectWordRight` | Select Word Right | `alt-shift-right` | Built |
| `MoveToLineStart` | Move to Line Start | `cmd-left` | Built |
| `SelectToLineStart` | Select to Line Start | `shift-cmd-left` | Built |
| `MoveToLineEnd` | Move to Line End | `cmd-right` | Built |
| `SelectToLineEnd` | Select to Line End | `shift-cmd-right` | Built |
| `MoveToDocumentStart` | Move to Document Start | `cmd-up` | Built |
| `SelectToDocumentStart` | Select to Document Start | `shift-cmd-up` | Built |
| `MoveToDocumentEnd` | Move to Document End | `cmd-down` | Built |
| `SelectToDocumentEnd` | Select to Document End | `shift-cmd-down` | Built |
| `DeleteLeft` | Delete Left | `backspace` | Built |
| `DeleteRight` | Delete Right | `delete` | Built |
| `DeleteWordLeft` | Delete Word Left | `alt-backspace` | Built |
| `DeleteToLineStart` | Delete to Line Start | `cmd-backspace` | Built |
| `InsertNewline` | Insert Line Break | `enter` | Built |
| `Indent` | Indent | `tab` | Built |
| `Outdent` | Outdent | `shift-tab` | Built |
| `CollapseSelections` | Collapse to One Caret | `escape` | Built |
| `AddCaretAbove` | Add Caret Above | `alt-cmd-up` | Built |
| `AddCaretBelow` | Add Caret Below | `alt-cmd-down` | Built |
| `AddCaretsToLineEnds` | Add Carets to Line Ends | `alt-shift-i` | Built |
| `SelectNextOccurrence` | Select Next Occurrence | `cmd-d` | Built |
| `SelectAllOccurrences` | Select All Occurrences | `shift-cmd-l` | Built |
| `UnselectLastOccurrence` | Unselect Last Occurrence | `cmd-u` | Built |
| `SkipOccurrence` | Skip Occurrence | `Unbound` | Built |
| `MoveLineUp` | Move Line Up | `alt-up` | Built |
| `MoveLineDown` | Move Line Down | `alt-down` | Built |
| `DuplicateLine` | Duplicate Line | `alt-shift-down` | Built |
| `DeleteLine` | Delete Line | `shift-cmd-k` | Built |
| `NewLineBelow` | New Line Below | `cmd-enter` | Built |
| `NewLineAbove` | New Line Above | `alt-cmd-enter` | Built |
| `MoveToMatchingBracket` | Go to Matching Bracket | `cmd-\|` | Built |
| `MoveToBlockStart` | Go to Block Start | `ctrl-alt-[` | Built |
| `MoveToBlockEnd` | Go to Block End | `ctrl-alt-]` | Built |
| `ExpandSelection` | Expand Selection | `ctrl-shift-right` | Built |
| `ShrinkSelection` | Shrink Selection | `ctrl-shift-left` | Built |
| `CopyReference` | Copy Reference | `alt-shift-cmd-c` | Built |
| `Find` | Find… | `cmd-f` | Built |
| `FindNext` | Find Next | `cmd-g` | Built |
| `FindPrevious` | Find Previous | `shift-cmd-g` | Built |
| `ToggleFindCaseSensitive` | Match Case | `Unbound` | Built |
| `ToggleFindWholeWord` | Match Whole Word | `alt-cmd-w` | Built |
| `ToggleFindRegex` | Use Regular Expression | `alt-cmd-r` | Built |
| `ToggleFindInSelection` | Find in Selection | `Unbound` | Built |
| `SelectAllMatches` | Select All Matches | `ctrl-cmd-g` | Built |
| `Replace` | Replace… | `alt-cmd-f` | Built |
| `ReplaceOne` | Replace | Unbound | Built |
| `ReplaceAll` | Replace All | Unbound | Built |
| `ReindentLines` | Reindent Lines | `ctrl-alt-i` | Built |
| `ToggleBlockComment` | Toggle Block Comment | `alt-shift-a` | Built |
| `ToggleComment` | Toggle Comment | `cmd-/` | Built |
| `Fold` | Fold | `alt-cmd-[` | Built |
| `Unfold` | Unfold | `alt-cmd-]` | Built |
| `FoldAll` | Fold All | `alt-cmd-{` | Built |
| `UnfoldAll` | Unfold All | `alt-cmd-}` | Built |
| `Project` | Project | `cmd-1` | Built |
| `Structure` | Structure | `cmd-7` | Built |
| `Git` | Git | `cmd-9` | Built |
| `Problems` | Problems | `cmd-6` | Built |
| `Terminal` | Terminal | `alt-f12` | Built |
| `Run` | Run | `cmd-4` | Built |
| `Debug` | Debug | `cmd-5` | Built |
| `CommandPalette` | Command Palette… | `shift-cmd-p` | Built |
| `ZoomIn` | Zoom In | `cmd-=` | Built |
| `ZoomOut` | Zoom Out | `cmd--` | Built |
| `ActualSize` | Actual Size | `cmd-0` | Built |
| `LastEditLocation` | Last Edit Location | `shift-cmd-backspace` | Built |
| `Back` | Back | `cmd-[` | Built |
| `Forward` | Forward | `cmd-]` | Built |
| `GoToDefinition` | Go to Definition | `f12` | Built |
| `GoToTypeDefinition` | Go to Type Definition | `shift-cmd-f12` | Built |
| `GoToImplementation` | Go to Implementation | `cmd-f12` | Built |
| `SignatureHelp` | Signature Help | `shift-cmd-space` | Built |
| `TriggerCompletion` | Trigger Completion | `ctrl-space` | Built |
| `ShowHover` | Show Hover | `f1` | Built |
| `RestartLanguageServer` | Restart Language Server | `Unbound` | Built |
| `GoToFile` | Go to File… | `cmd-p` | Built |
| `GoToLine` | Go to Line… | `ctrl-g` | Built |
| `FileStructure` | File Structure… | `shift-cmd-o` | Built |
| `GoToSymbol` | Go to Symbol… | `cmd-t` | Built |
| `RecentFiles` | Recent Files | `ctrl-r` | Built |
| `NextRecentTab` | Next Recent Tab | `ctrl-tab` | Built |
| `PreviousRecentTab` | Previous Recent Tab | `ctrl-shift-tab` | Built |
| `NextProblem` | Next Problem | `f8` | Built |
| `PreviousProblem` | Previous Problem | `shift-f8` | Built |
| `KeyboardShortcuts` | Keyboard Shortcuts | `Unbound` | Built |
| `ProjectMenu` | Project menu | `Unbound` | Built |
| `RunConfigurations` | Run configurations | `ctrl-alt-r` | Built |
| `Open` | Open | `Unbound` | Built |
| `Expand` | Expand | `Unbound` | Built |
| `Collapse` | Collapse | `Unbound` | Built |
| `New` | New | `Unbound` | Built |
| `NewFolder` | New Folder | `Unbound` | Built |
| `CopyPath` | Copy Path | `Unbound` | Built |
| `CopyRelativePath` | Copy Relative Path | `Unbound` | Built |
| `RevealInFinder` | Reveal in Finder | `Unbound` | Built |
| `Rename` | Rename… | `Unbound` | Built |
| `MoveToTrash` | Move to Trash | `Unbound` | Built |
| `SelectTypeScriptVersion` | Select TypeScript Version… | `Unbound` | Built |
| `RevealInProjectTree` | Reveal in Project Tree | `alt-f1` | Built |
| `CloseOthers` | Close Others | `Unbound` | Built |
| `CloseAll` | Close All | `Unbound` | Built |
| `HideToolWindow` | Hide Tool Window | `shift-escape` | Built |
| `RunSelected` | Run Configuration | `shift-f10` | Built |
| `NewTerminalSession` | New Terminal Session | `Unbound` | Built |
| `CloseTerminalSession` | Close Terminal Session | `Unbound` | Built |
| `ClearTerminal` | Clear Terminal | `Unbound` | Built |
| `TerminalCopy` | Copy from Terminal | `Unbound` | Built |
| `TerminalPaste` | Paste into Terminal | `Unbound` | Built |
| `TerminalSelectAll` | Select All in Terminal | `Unbound` | Built |
| `NextDockTab` | Next Dock Tab | `Unbound` | Built |
| `PreviousDockTab` | Previous Dock Tab | `Unbound` | Built |
| `Stop` | Stop | `cmd-f2` | Built |
| `Rerun` | Rerun | `cmd-r` | Built |
| `NpmScripts` | npm Scripts | `Unbound` | Built |
| `EditConfigurations` | Edit Configurations… | `Unbound` | Built |
| `SaveConfiguration` | Save Configuration | `Unbound` | Built |
| `OpenInBrowser` | Open in Browser | `Unbound` | Built |
| `Services` | Services | `cmd-8` | Built |
| `ShowChangeAtCaret` | Show Change at Caret | `Unbound` | Built |
| `RollbackHunk` | Rollback Hunk | `Unbound` | Built |
| `StageHunk` | Stage Hunk | `Unbound` | Built |
| `ShowDiff` | Show Diff | `Unbound` | Built |
| `ToggleDiffLayout` | Toggle Diff Layout | `Unbound` | Built |
| `NextChange` | Next Change | `f7` | Built |
| `PreviousChange` | Previous Change | `shift-f7` | Built |
| `ResolveConflicts` | Resolve Conflicts… | `Unbound` | Built |
| `AcceptLeft` | Accept Left | `Unbound` | Built |
| `AcceptRight` | Accept Right | `Unbound` | Built |
| `AcceptBoth` | Accept Both | `Unbound` | Built |
| `MarkResolved` | Mark Resolved | `Unbound` | Built |
| `Branches` | Branches… | `Unbound` | Built |
| `NewBranch` | New Branch… | `Unbound` | Built |
| `UpdateProject` | Update Project | `Unbound` | Built |
| `Push` | Push | `Unbound` | Built |
| `Fetch` | Fetch | `Unbound` | Built |
| `CancelGitOperation` | Cancel Git Operation | `Unbound` | Built |
| `CloneRepository` | Clone Repository… | `Unbound` | Built |
| `Commit` | Commit | `cmd-k` | Built |
| `StageSelection` | Stage Selection | `alt-cmd-a` | Built |
| `FindInFiles` | Find in Files… | `shift-cmd-f` | Built |
| `FindToolWindow` | Find Tool Window | `cmd-3` | Built |
| `NextOccurrence` | Next Occurrence | Unbound | Built |
| `PreviousOccurrence` | Previous Occurrence | Unbound | Built |
| `ExpandAllResults` | Expand All Results | Unbound | Built |
| `CollapseAllResults` | Collapse All Results | Unbound | Built |
| `RerunFind` | Rerun Search | Unbound | Built |
| `CloseFindTab` | Close Search Tab | Unbound | Built |
| `PinFindTab` | Pin Search Tab | Unbound | Built |
| `ReplaceInFiles` | Replace in Files… | `shift-cmd-r` | Built |
| `ReplaceSelectedInFiles` | Replace Selected in Files | Unbound | Built |
| `ReplaceAllInFiles` | Replace All in Files | Unbound | Built |
| `FindUsages` | Find Usages | `alt-f7` | Built |
| `ShowUsages` | Show Usages | `alt-cmd-f7` | Built |
| `SearchEverywhere` | Search Everywhere… | `shift shift` | Built |
| `NextFindTab` | Next Find Tab | Unbound | Built |
| `PreviousFindTab` | Previous Find Tab | Unbound | Built |
| `ToggleLineBreakpoint` | Toggle Line Breakpoint | `cmd-f8` | Built |
| `ToggleBreakpointEnabled` | Toggle Breakpoint Enabled | `Unbound` | Built |
| `DebugSelected` | Debug Configuration | `shift-f9` | Built |
| `DebugResume` | Resume Program | Unbound | Built |
| `DebugPause` | Pause Program | Unbound | Built |
| `DebugStepOver` | Step Over | Unbound | Built |
| `DebugStepInto` | Step Into | Unbound | Built |
| `DebugStepOut` | Step Out | Unbound | Built |
| `DebugRestart` | Restart Debug Session | Unbound | Built |
| `DebugStop` | Stop Debugging | Unbound | Built |
| `EvaluateExpression` | Evaluate Expression… | `alt-f8` | Built |
| `QuickEvaluate` | Quick Evaluate Expression | `alt-cmd-f8` | Built |
| `RunTestsInFile` | Run Tests in File | Unbound | Built |
| `Tests` | Tests | Unbound | Built |
| `RerunTests` | Rerun Tests | Unbound | Built |
| `RerunFailedTests` | Rerun Failed Tests | Unbound | Built |
| `GoToTestOrSubject` | Go to Test or Subject | `shift-cmd-t` | Built |
| `MaximizeToolWindow` | Maximize Tool Window | `cmd-"` | Built |
| `HideAllToolWindows` | Hide All Tool Windows | Unbound | Built |
| `JumpToLastToolWindow` | Jump to Last Tool Window | Unbound | Built |
| `ResizeToolWindowLeft` | Resize Tool Window Left | Unbound | Built |
| `ResizeToolWindowRight` | Resize Tool Window Right | Unbound | Built |
| `ResizeToolWindowUp` | Resize Tool Window Up | Unbound | Built |
| `ResizeToolWindowDown` | Resize Tool Window Down | Unbound | Built |
| `CloseProject` | Close Project | Unbound | Built |
| `RefactorPreview` | Refactor Preview | `Unbound` | Built |
| `ShowContextActions` | Show Context Actions | `alt-enter` | Built |
| `RenameSymbol` | Rename Symbol… | `shift-f6` | Built |
| `RefactorThis` | Refactor This… | `ctrl-t` | Built |
| `ExtractVariable` | Extract Variable… | `alt-cmd-v` | Built |
| `ExtractConstant` | Extract Constant… | `alt-cmd-c` | Built |
| `ExtractFunction` | Extract Function… | `alt-cmd-m` | Built |
| `ExtractTypeAlias` | Extract Type Alias… | `Unbound` | Built |
| `ExtractInterface` | Extract Interface… | `Unbound` | Built |
| `InlineSymbol` | Inline… | `alt-cmd-n` | Built |
| `ConvertExport` | Convert Default or Named Export | `Unbound` | Built |
| `ConvertParametersToObject` | Convert Parameters to Destructured Object | `Unbound` | Built |
| `MoveFile` | Move… | `Unbound` | Built |
| `CopyFile` | Copy… | `Unbound` | Built |
| `FixAllEslintProblems` | Fix All ESLint Problems | Unbound | Built |
| `ReformatCode` | Reformat Code | `alt-cmd-l` | Built |
| `OptimizeImports` | Optimize Imports | `ctrl-alt-o` | Built |
| `CancelActionsOnSave` | Cancel Actions on Save | Unbound | Built |
| `EditBreakpoint` | Edit Breakpoint… | Unbound | Built |
| `ShowBreakpoints` | View Breakpoints | `shift-cmd-f8` | Built |
| `DebugDetach` | Detach Debugger | Unbound | Built |
| `DebugAttach` | Attach to Node.js/Chrome… | Unbound | Built |
| `CallHierarchyWindow` | Call Hierarchy Tool Window | Unbound | Built |
| `ShowCallHierarchy` | Call Hierarchy | `ctrl-alt-h` | Built |
| `RecentLocations` | Recent Locations | `shift-cmd-e` | Built |
| `ToggleInlayHints` | Toggle Inlay Hints | Unbound | Built |
| `TypeInfo` | Type Info | `ctrl-shift-p` | Built |
| `QuickDefinition` | Quick Definition | `alt-space` | Built |
| `PreviousMember` | Previous Member | `ctrl-shift-up` | Built |
| `NextMember` | Next Member | `ctrl-shift-down` | Built |
| `SelectToPreviousMember` | Select to Previous Member | Unbound | Built |
| `SelectToNextMember` | Select to Next Member | Unbound | Built |
| `SelectToBlockStart` | Select to Block Start | `ctrl-alt-{` | Built |
| `SelectToBlockEnd` | Select to Block End | `ctrl-alt-}` | Built |
| `CompleteStatement` | Complete Current Statement | `shift-cmd-enter` | Built |
| `SplitRight` | Split Right | `cmd-\` | Built |
| `SplitDown` | Split Down | Unbound | Built |
| `FocusNextSplit` | Focus Next Split | `alt-tab` | Built |
| `FocusPreviousSplit` | Focus Previous Split | `alt-shift-tab` | Built |
| `SplitAndMoveRight` | Split and Move Right | Unbound | Built |
| `SplitAndMoveDown` | Split and Move Down | Unbound | Built |
| `MoveTabToOtherSplit` | Move Tab to Other Split | Unbound | Built |
| `Unsplit` | Unsplit | Unbound | Built |
| `UnsplitAll` | Unsplit All | Unbound | Built |
| `OpenInOtherSplit` | Open in Other Split | Unbound | Built |
| `ColumnSelectionMode` | Column Selection Mode | `cmd-*` | Built |
| `ToggleSoftWrap` | Soft Wrap | Unbound | Built |
| `ShowHistory` | Show History | Unbound | Built |
| `RevertToRevision` | Revert to This Revision | Unbound | Built |
| `ShowHistoryForSelection` | Show History for Selection | Unbound | Built |
| `PutLabel` | Put Label… | Unbound | Built |
| `RecentChanges` | Recent Changes | `alt-shift-c` | Built |
| `FilterHistory` | Filter Revisions | Unbound | Built |
| `RunFile` | Run File | `ctrl-shift-r` | Built |
| `CompileTypeScript` | Compile TypeScript | Unbound | Built |
| `RunInstall` | Run Install | Unbound | Built |
| `DismissInstallNotice` | Dismiss Install Notice | Unbound | Built |
| `PasteSimple` | Paste Simple | `alt-shift-cmd-v` | Built |
| `CyclicExpandWord` | Cyclic Expand Word | `alt-/` | Built |
| `CyclicExpandWordBackward` | Cyclic Expand Word (Backward) | `alt-?` | Built |
| `PasteFromHistory` | Paste from History… | `shift-cmd-v` | Built |
| `MoveSymbol` | Move Symbol… | `f6` | Built |
| `TogglePowerSave` | Power Save Mode | Unbound | Built |
| `HighlightAllProblems` | Highlighting: All Problems | Unbound | Built |
| `HighlightSyntaxOnly` | Highlighting: Syntax Only | Unbound | Built |
| `HighlightNone` | Highlighting: None | Unbound | Built |
| `RefreshProjectErrors` | Refresh Project Errors | Unbound | Built |
| `HighlightingLevel` | Highlighting Level… | `alt-shift-cmd-h` | Built |
| `RestartServerWithMoreMemory` | Restart TypeScript Server with More Memory | Unbound | Built |
| `TypeScriptServerMenu` | TypeScript Server… | Unbound | Built |
| `TypeScriptServerSettings` | TypeScript Server Settings… | Unbound | Built |
| `CodeStyleSettings` | Code Style… | Unbound | Built |
| `GitShowHistory` | Git: Show History | Unbound | Built |
| `GitShowHistoryForSelection` | Git: Show History for Selection | Unbound | Built |
| `StashChanges` | Stash Changes… | Unbound | Built |
| `Annotate` | Annotate with Git Blame | Unbound | Built |
| `Pull` | Pull | Unbound | Built |
| `VcsOperations` | VCS Operations… | `ctrl-v` | Built |
| `SurroundWith` | Surround With… | `alt-cmd-t` | Built |
| `PostfixTemplateSettings` | Postfix Templates… | Unbound | Built |
| `Generate` | Generate… | Unbound | Built |
| `ImplementMembers` | Implement Members… | `ctrl-i` | Built |
| `OverrideMethods` | Override Methods… | `ctrl-o` | Built |
| `IntroduceField` | Introduce Field… | `ctrl-alt-f` | Built |
| `ChangeSignature` | Change Signature… | `cmd-f6` | Built |
| `SafeDelete` | Safe Delete… | `cmd-delete` | Built |
| `ExtractComponent` | Extract Component… | Unbound | Built |
| `ConvertToFunctionComponent` | Convert to Function Component | Unbound | Built |
| `ConvertToClassComponent` | Convert to Class Component | Unbound | Built |
| `WebLanguageServerMenu` | Web Language Servers… | Unbound | Built |
| `RestartWebLanguageServers` | Restart Web Language Servers | Unbound | Built |
| `WebLanguageSettings` | Web Languages Settings… | Unbound | Built |
| `StylelintFixAll` | Fix All Stylelint Problems | Unbound | Built |
| `ExpandEmmetAbbreviation` | Expand Emmet Abbreviation | Unbound | Built |
| `DebugInBrowser` | Debug in Browser | Unbound | Built |
| `RunTestsWithCoverage` | Run Tests with Coverage | Unbound | Built |
| `Coverage` | Coverage | Unbound | Built |
| `ToggleBookmark` | Toggle Bookmark | `f3` | Built |
| `ToggleBookmarkWithMnemonic` | Toggle Bookmark with Mnemonic | `alt-f3` | Built |
| `ShowBookmarks` | Show Bookmarks | `cmd-f3` | Built |
| `JumpToBookmark0` | Jump to Bookmark 0 | `ctrl-0` | Built |
| `JumpToBookmark1` | Jump to Bookmark 1 | `ctrl-1` | Built |
| `JumpToBookmark2` | Jump to Bookmark 2 | `ctrl-2` | Built |
| `JumpToBookmark3` | Jump to Bookmark 3 | `ctrl-3` | Built |
| `JumpToBookmark4` | Jump to Bookmark 4 | `ctrl-4` | Built |
| `JumpToBookmark5` | Jump to Bookmark 5 | `ctrl-5` | Built |
| `JumpToBookmark6` | Jump to Bookmark 6 | `ctrl-6` | Built |
| `JumpToBookmark7` | Jump to Bookmark 7 | `ctrl-7` | Built |
| `JumpToBookmark8` | Jump to Bookmark 8 | `ctrl-8` | Built |
| `JumpToBookmark9` | Jump to Bookmark 9 | `ctrl-9` | Built |
| `Bookmarks` | Bookmarks | `cmd-2` | Built |
| `TodoWindow` | TODO | Unbound | Built |
| `ToggleNavigationBar` | Navigation Bar | Unbound | Built |
| `JumpToNavigationBar` | Jump to Navigation Bar | `alt-home` | Built |
| `NewScratchFile` | New Scratch File… | `shift-cmd-n` | Built |
| `ToggleFullScreen` | Full Screen | Unbound | Built |
| `ToggleDistractionFree` | Distraction-Free Mode | Unbound | Built |
| `ToggleZen` | Zen Mode | Unbound | Built |
| `TogglePresentation` | Presentation Mode | Unbound | Built |
| `QuickSwitch` | Quick Switch… | `` ctrl-` `` | Built |
| `FrameworksSettings` | Frameworks Settings… | Unbound | Built |
| `FileWatchersSettings` | File Watchers… | Unbound | Built |
| `FileWatchersStatusMenu` | File Watchers Status | Unbound | Built |
| `CheckDependencyVulnerabilities` | Check Dependencies for Vulnerabilities | Unbound | Built |
| `PythonInterpreterMenu` | Python Interpreter | Unbound | Built |
| `PythonSettings` | Python Settings… | Unbound | Built |
| `CopyRustAnalyzerInstallCommand` | Copy rust-analyzer Install Command | Unbound | Built |
| `RustSettings` | Rust Settings… | Unbound | Built |
| `RunAllTests` | Run All Tests | Unbound | Built |
| `AgentChat` | Agent Chat | Unbound | Built |
| `CopyAgentInstallCommand` | Copy Agent Install Command | Unbound | Built |
| `AskAgentAboutSelection` | Ask Agent About Selection | `ctrl-cmd-a` | Built |
| `AgentsSettings` | Agents Settings… | Unbound | Built |

<!-- /actions -->

Open Refactor This with ⌃T in the editor or from the Command Palette. Type to
filter the available refactorings, use ↑ and ↓ to select one, or press a number
from 1 through 9 once the results arrive. When a refactoring has several scopes, choose one before applying.
⌥⌘V extracts into the innermost available variable scope, ⌥⌘C into the outermost
constant scope, and ⌥⌘M opens the function scope chooser when there are several
choices. ⌥⌘N inlines a variable when the language server supplies the edit.

With focus on the Project Tree, ⇧F6 renames the selected file or folder in
place, F6 opens Move and F5 opens Copy for it. Enter an existing destination folder inside the project. Copy
also lets you change the name and applies TypeScript import edits only inside
the copy. Undo sends the copy to the Trash if it is unchanged.
In the editor, F6 moves the symbol at the caret to another file.

With focus on the Find results, ⌥⌘→ selects the next Find tab and ⌥⌘← selects the previous tab. Both include pinned tabs and wrap at the ends.

`alt-shift-i` adds carets to line ends and replaces the character `ˆ` that this key types on a US layout.

⌘V re-indents pasted blocks to the caret’s indentation. Paste Simple (⌥⇧⌘V) keeps the copied indentation.

Go to Matching Bracket uses ⇧⌘\, registered as `cmd-\|` because macOS reports the shifted symbol without Shift. For symbol keys, write the shifted character in `keymap.json` instead of adding `shift-` to the unshifted symbol.
Go to Matching Bracket also uses ⇧⌘M (`shift-cmd-m`).
Select to Block Start and End use ⌃⌥⇧[ and ⌃⌥⇧], written as `ctrl-alt-{` and `ctrl-alt-}`.
Cyclic Expand Word uses ⌥/ and replaces the `÷` that this key types on a US layout. The backward action uses ⌥⇧/, registered as `alt-?`.

Column Selection Mode uses ⇧⌘8, registered as `cmd-*`. The Edit menu also toggles it for the focused editor tab. When the status bar shows **Column**, drag, Shift-click, or use Shift with the arrow keys to select a rectangle.

With no selection, ⌘C copies the whole line and ⌘X cuts it; at multiple carets,
each distinct line is taken once. Cutting an unterminated last line also removes
the preceding newline, leaving no empty last line. The clipboard keeps the line's
trailing newline so pasting inserts it above the current line.

Toggle Comment uses `//` in TypeScript/JavaScript and approved JSONC files:
`tsconfig.json`, `jsconfig.json`, `tsconfig.*.json`, `jsconfig.*.json`, and the
settings/keymap paths loaded by Fogbow. TypeScript reads extended compiler configurations as JSONC,
so the dotted compiler-config names retain comment support. Other JSON files
have no comment action. Among JSX children, a current syntax tree selects
`{/* … */}`; a command waits at most 100 ms for a fresh tree before using the
text fallback.

Toggle Block Comment uses `alt-shift-a`; this binding replaces the character `Å` that the key types on a US layout. It wraps selections with `/* … */` (or `{/* … */}` among JSX children), and toggles an exact enclosing wrapper off.

Reindent Lines rewrites the leading whitespace of the selected lines (or each caret’s line) in one undo step, using the document’s indentation settings. A current tree supplies nesting levels and protects template-string and block-comment contents; without one, bracket depth supplies the level.

⌘Y also opens Quick Definition when the editor has focus.

⌃V opens **VCS Operations…** in a Git repository, matching JetBrains on macOS.
It replaces AppKit page-down in Fogbow text views. A focused terminal receives
the original literal-next byte `0x16`. Type to filter, press Enter to run the
selected action, or use 1–9 with an empty query. **Rollback Hunk** is disabled
unless the active document has a change at the caret.

## Terminal and dock bindings

With Terminal focused, ⌘T opens a session, ⌘W closes the current session and
⌘K clears it. ⌘C, ⌘V and ⌘A copy, paste and select all in the terminal. In
Terminal or Run, ⇧⌘] and ⇧⌘[ switch to the next or previous session or result
tab. These defaults apply in their tool-window contexts.

While the dock has focus, the Undo, Redo, Cut, Copy, Paste and Select All
keystrokes leave the editor alone. In Terminal, bindings whose first stroke
has no Command modifier yield to terminal input, except Terminal and Hide
Tool Window. The terminal consumes these strokes even when it has no bytes
to send, so they cannot trigger matching native menu shortcuts. Esc goes to
the shell when no composition is active. Use ⌥F12 or ⇧Esc to hide the dock
and return focus to the editor.

⇧Esc hides the focused dock. From the editor or Find bar it targets the bottom dock.
⇧⌘' maximizes or restores the bottom dock. macOS reports it as `cmd-"` in the keymap.
⌃⌥← and ⌃⌥→ move the divider of the focused side dock, including when the Project tree
has focus. ⌃⌥↑ and ⌃⌥↓ move the divider of the focused bottom dock. Terminal sends
these arrows to the shell. Hide All Tool Windows remembers the open docks so a second
invocation can restore them. Use the command palette or bind it and Jump to Last Tool
Window in `keymap.json`.

In Refactor Preview, ↑ and ↓ select a row, Space toggles its checkbox and
← and → collapse or expand the selected file. Use ⌘Enter to apply the
selected edits, or ⌘. to cancel. Esc returns focus to the editor while the
preview stays open.

Use ⌘6 or the Problems stripe button to toggle the Problems tool window.
**File** shows diagnostics for the active document. **Project Errors** groups
diagnostics from open documents and project checks by file. The scope picker
filters the Project Errors display. The severity toggles keep their total
counts for the selected scope while hiding matching rows. With Problems focused,
↑ and ↓ select a row, ← and → collapse and expand a file group, and Enter, F4,
or double-click opens the selected diagnostic in the editor. [Named scopes](scopes.md#where-to-choose-a-scope)

## Search bindings

- ⌘⇧F opens Find in Files with the query focused.
- ⌘⇧R opens Replace in Files with the query focused. Tab moves to the replacement field.
- ⌘3 shows or hides the Find tool window, including before the first search.
- The query, file mask, and directory fields take ⌘A, ⌘C, ⌘V, and ⌘Z while they have dock focus.
- In the Find results context, ⌘= and ⌘- expand and collapse all results. ⌘⌥↓ and ⌘⌥↑ select the next and previous match. Outside Find, these shortcuts keep their editor behavior.
- With focus in Find, ⌘R reruns the active search and ⌘W closes its tab. These shortcuts shadow Rerun and Close Tab inside the Find dock.
- ⌥F7 opens Find Usages for the symbol at the caret when the language server supports references.
- ⌘⌥F7 opens Show Usages at the caret.
- In Show Usages, ⌘⌥F7 switches between Project Files and All places on a fresh popup. ⌥F7 opens the results in Find, where the scope picker offers the full list. [Named scopes](scopes.md#where-to-choose-a-scope)
- Tap Shift twice within one second with no intervening key to open Search Everywhere. In the terminal the gesture has no effect. To remove it, add `{"key":"shift shift","action":null}` to `keymap.json`.

## Debugger and test bindings

Click the line-number gutter to toggle a breakpoint on that line. Press ⌘F8
to toggle one at the primary caret. Option-click to disable or re-enable it, or
run Toggle Breakpoint Enabled from the command palette.

Press ⇧F9 or click Debug in the title bar to launch the selected Node command
configuration in a trusted project.

Press ⌘5 to toggle the Debug tool window. While a debug session is live, F8
steps over, F7 steps into, ⇧F8 steps out, and F9 resumes the program. The
terminal continues to receive these keys when it has focus. Outside a debug
session, F8 and ⇧F8 navigate problems, and F7 navigates changes in Git views.

Click a test's gutter icon and choose Run, or use Run Tests in File from the
command palette. Running tests requires a trusted project and an installed
runner for the active test file.

Press ⇧⌘T or choose **Go to Test or Subject** from the command palette to
jump between an open JavaScript or TypeScript file and its counterpart.

Right-click or Control-click a breakpoint disc to edit it. Shift-click in the
line-number gutter of a debuggable file to add a logpoint and focus Log message,
or edit the breakpoint already there. You can also choose **Edit Breakpoint…**
from the command palette with the caret on a breakpoint.

Press ⇧⌘F8 or choose **View Breakpoints** to open the Breakpoints tab in Debug
and focus its list. Use ↑ and ↓ to move between rows, ← and → to collapse
or expand a file, Space to toggle a breakpoint, and Delete or Backspace to
remove it. Press Enter or F4 to open its source.

In the Debug Console input, press Enter to evaluate or Shift+Enter to add a
line. During text composition, those keys and Tab commit the marked text,
and Escape cancels it. Escape in the input returns focus to the editor
when there is no marked text.

Press ↑ on the first line to recall an older expression, or ↓ on the last
line to recall a newer one or return to your draft. On other lines the arrows
move the caret. During text composition, ↑ and ↓ leave the input in place.
The console remembers the last 50 distinct expressions across debug sessions
until you switch projects or quit. The Evaluate dialog has its own history.

When the adapter supports completions, Tab and Ctrl+Space request suggestions.
While the list is open, ↑ and ↓ select a suggestion, Enter and Tab insert it,
and Escape closes the list. Ctrl+Space has no effect during text composition.

Choose **Detach Debugger** from the command palette to end an attach session
and leave the process running.

Choose **Attach to Node.js/Chrome…** from the command palette to attach to a
Node.js inspector. Type the address or press Enter for `127.0.0.1:9229`.
Use **Attach Debugger** above the integrated terminal when Node prints a
local inspector address, or select the terminal offer from the attach picker.

## Welcome screen and project layout

Start Fogbow without a folder argument to see the welcome screen. Search up
to 50 recent projects, choose Open Folder or Clone Repository, or open Settings
and Keymap in an editor tab. File › Close Project returns to welcome in the
same window. Older Fogbow versions can trim the shared recent-projects list
to 10 when they record a project.

Double-click empty title-bar space or the title path to use the macOS
title-bar action for that window.

Fogbow saves tool window positions, visibility, and sizes for each opened
folder in `layout/v1/<key>.json` under the application support directory. The
key identifies the canonical folder so a symlink to the same folder uses the
same layout. The file stays outside the repository. A corrupt file or an
unsupported version restores the default layout.

Hide All Tool Windows and Jump to Last Tool Window are unbound by default so
Fogbow can retain the existing editor and tool window shortcuts. Run either
action from the command palette or assign a binding in `keymap.json`.

## Find and context action bindings

Inside a Find field, ⌥Enter selects all matches and ⌥⌘C toggles Match Case.
⌥⌘L toggles Find in Selection.
With the editor focused, ⌥Enter opens Show Context Actions even if Find is
open, and ⌃⌘G selects all matches from the open Find bar. The editor reserves
⌥⌘C for Extract Constant. In Show Context Actions, type to filter, use ↑ or
↓ to see the selected change, and press Enter to apply it or review its
changes in Refactor Preview.
⌥⌘Enter runs Replace All in the Find or Replace field and New Line Above when
the editor has focus.

In the Project tree or Search Everywhere, press ⇧Enter on a file result to
open it in the next editor split. Fogbow creates a split to the right if
the editor has one group. ⇧Enter inserts a line break when the editor has
focus.

Right-click an editor tab to split, move the tab to another group, or merge
groups with **Unsplit** or **Unsplit All**. **Split and Move** requires another
tab in the source group. **Close Others** and **Close All** close tabs in the
target group. A shared file stays open in its other groups, and Fogbow asks
about unsaved changes when closing its last tab.

## Project check

The Problems dock's **Project Errors** tab checks the saved files in a trusted
folder with a root `tsconfig.json`. Set `problems.projectErrors` to `false` to
turn off the background compiler. The Problems dock continues to display live
editor diagnostics. If a check exceeds two minutes, reopening the project or
toggling the setting re-enables automatic checks.

[Compiler selection and project limits](format-and-lint.md#project-check)

Choose **Compile TypeScript** from the Command Palette in a trusted project,
or right-click a `tsconfig*.json` file in the Project tree to compile it directly.
The project's compiler runs in the Run tool window with `--noEmit --pretty false`.
Its completed diagnostics replace the rows in **Problems → Project Errors**.
The header shows the selected configuration, for example `Compile: tsconfig.json`,
even when the automatic check is off.
The next automatic check after a save uses the chosen configuration for this
project session. With project references, `tsc -p` can report TS6305 if the
referenced outputs have yet to be built.

## Code quality bindings

Choose **Edit → Fix All ESLint Problems** or search for the action in the command
palette while editing a file covered by the project's ESLint configuration.
You can give it a shortcut in `keymap.json` under `FixAllEslintProblems`.

In a JavaScript or TypeScript editor, press ⌥⌘L or choose **Edit → Reformat Code**.
The command formats the whole file or the selected text.

With `prettier.enabled` on, Fogbow uses Prettier when a `package.json` from
the file's folder up to the project root lists `prettier` with a string version
in `dependencies` or `devDependencies`. A Prettier configuration file is optional.
The TypeScript formatter handles files without a declaration and all files when
the setting is off.

Press ⌃⌥O or choose **Edit → Optimize Imports** to organize imports in the
active JavaScript or TypeScript editor.

## Actions on save

The `actionsOnSave.*` settings default to off. On ⌘S, Fogbow runs the
enabled actions in order and then applies EditorConfig cleanup before writing
the file. The order is Optimize Imports, ESLint Fix, then Reformat. One ⌘Z
undoes the changes made by the run. Save All, save-on-close and quit saves use
the ordinary save flow. Enable `actionsOnSave.reformatWeb` to reformat CSS,
SCSS, Less, HTML, Vue and Svelte on ⌘S when Prettier or their language server
is available, or to format Rust with rust-analyzer on ⌘S.
The `actionsOnSave.reformat` setting controls JavaScript and TypeScript.

Enable `actionsOnSave.reformatPython` to run Ruff followed by EditorConfig
cleanup on ⌘S in Python files. This setting defaults to off. The Python save
plan uses only these two steps. A save can ask Ruff to format in Power Save
Mode. If Ruff is unavailable or formatting fails, the run reports the
reason and continues to write the file.

If you edit the file or start a composition during a run, Fogbow discards the
pending result and saves the snapshot from the last applied step. Your later
edits stay in the editor for the next save. An unavailable or failed step is
recorded and the run continues. TypeScript requests use the language server's
request timeout. ESLint Fix and Prettier each have a 10-second limit.

While the actions run, the status bar shows **Running actions on save…**.
Click **×** there, or choose **Cancel Actions on Save** in the Command Palette
(⇧⌘P), to stop the run for the active file. Fogbow saves the snapshot from
the last applied step. Any later edits stay in the editor for the next save.
Escape remains available to the editor and the active input method.

A failed, skipped or stopped action shows a warning in the status bar.
Click it to see each recorded step, its outcome and how long it took.
The next clean save clears the warning. An action that does not apply to the
file or project leaves the status bar clear.

## Soft wrap

Set `editor.softWrap` to `true` to wrap every eligible file. With the global
setting off, files matching `editor.softWrap.files` still wrap by default.
Put semicolon-separated globs in this setting and use an empty string to
disable the file-name defaults.

Choose **View → Soft Wrap** or search for **Soft Wrap** in the Command Palette
to override the setting for the focused editor view until you close it.
Each split has its own override. Large File mode disables wrapping.

Up and Down follow the rows you see. Command+Left, Command+Right, Home and End
move to the edges of the current display row. Wraps preserve the file text and
its logical line numbers.

## Local History

Fogbow stores saved project file revisions under
`~/Library/Application Support/Fogbow/local-history/v1/`. Each project has an
event log in `projects/`. File contents are stored once and shared across
projects. Snapshots can contain sensitive text from the original files.

`localHistory.maxAgeDays` sets the retention age. `localHistory.maxSizeMB` sets
the size limit for all projects combined. Both settings reject 0. Fogbow skips
snapshots of files larger than 8 MiB and files containing NUL bytes or invalid
UTF-8.

Open **Local History** → **Show History** from the editor context menu, choose
**Show History** on a file in the Project tree, or find **Show History** in the
Command Palette. The History tab shows
the file's revisions beside a diff against its current text, including unsaved
edits. Expand a group of saves to compare its individual revisions. Use F7
and ⇧F7 to move between changes.

Select **Revert to This Revision** to replace the file's text, or click a
chevron in the diff to revert just that change. A revert leaves an open file
unsaved and writes a closed file to disk. Undo restores the previous text in
one step. Local History records the text before the revert.

Select text in one range and open **Local History** → **Show History for
Selection**, or use the Command Palette. Fogbow tracks the selected lines
back through consecutive revisions and lists the stored edits that touched
them. **Revert Selection** and the diff chevrons edit only the tracked lines.

Choose **Local History** → **Put Label…** in the editor context menu or find
**Put Label…** in the Command Palette to add a project-wide label. Type a
single-line name and press Enter to record it, or Escape to close the card.

Press ⌥⇧C or choose **Recent Changes** in the Command Palette to find project
labels, refactorings, version control operations, reverts, and external
changes. Type to filter by label or path. Select a result to open its revision
or an expanded change group in Local History. Choose **Revert Group** to
restore the stored versions of all files in that group.

The default Option-Shift-C binding replaces typing **Ç** in Fogbow while the
shortcut is available. Press it again to close the popup.

Click **Filter revisions** in a History tab or choose **Filter Revisions** from
the Command Palette. Type any part of the stored file text to narrow the
revisions. Folder history keeps change groups whose stored files contain the
text. Press ↑ or ↓ to compare revisions while typing. Enter returns focus to
the revision list and keeps the filter. Escape clears the text, and Escape on
an empty field returns focus to the list.

Local History pruning evicts expired revisions and removes the oldest remaining
revisions as needed to meet the size limit, even when a file has only one revision.

## Run and Compile TypeScript

In a trusted project, choose **Run File** in the Command Palette, press
Control-Shift-R, or choose **Run 'filename'** in the editor or Project tree
context menu. Fogbow runs the on-disk `.ts`, `.mts`, or `.cts` file from its
nearest package folder and opens its console in **Run**. Non-test TypeScript
files do not have a run gutter marker.

Fogbow uses Node.js type stripping by default on Node 22.18+ within the 22.x
series and on Node 23.6 and later. It passes `--experimental-strip-types` on
22.6–22.17 and 23.0–23.5. On older versions, it looks for a declared and
installed project-local `tsx`, then `ts-node`. If neither is available, Fogbow
shows which tools or Node versions you can install.

Node's built-in stripping requires explicit import extensions and ignores
`tsconfig.json` paths. It cannot run TypeScript syntax that needs
transformation, including enums, namespaces with runtime code, parameter
properties, and decorators. Running `ts-node` in an ESM package requires its
ESM loader. The Run console explains the chosen runner at the top.

To use a different command, save the temporary configuration with **Save
Configuration**, then edit its command line under **Edit Configurations**.
**Run File** uses that command when you run the file again.

**Compile TypeScript** in the Command Palette uses the only config in the
nearest directory that contains one. When several configs could apply, the
chooser lists project-relative paths closest to the active file first. Type to
filter, use the arrow keys to select, and press Enter or click a row to compile
it. Escape closes the chooser. You can also choose **Compile TypeScript** from
the Project tree context menu on a `tsconfig*.json` file to compile it directly.

## Install notice

In a trusted project, Fogbow checks the root package on open, on manifest or
lockfile changes, and when an install in **Run** exits. npm, pnpm, and Yarn
Classic look for `node_modules` and their respective install markers
(`.package-lock.json`, `.modules.yaml`, and `.yarn-integrity`). Yarn Berry
looks for `.yarn/install-state.gz` and supports projects that use Plug’n’Play
without `node_modules`. A missing marker or a marker over two seconds older
than the newest input is stale. pnpm includes `pnpm-workspace.yaml` in its
inputs. Bun checks for `node_modules`.

Fogbow remembers the dependency fingerprint of a fresh or successful
install. Missing `node_modules` brings the notice back even at that
fingerprint, unless it was dismissed there. Dismissal also lasts across reopen
for that fingerprint. Changing
dependency fields or lockfile content can bring back the notice. Touches,
scripts-only edits, and formatting preserve the fingerprint.

Choose **Run Install** in the Command Palette or on the root `package.json`
in the Project tree to run the detected manager in **Run**, including after
dismissal. An install completed in a terminal clears the notice at the next
check or when you choose **Run Install**.

## TypeScript server memory

Set `typescript.tsserver.maxMemory` in `settings.json` to change the TypeScript
server's Node heap limit. The default is 4096 MB. Use `0` for Auto, which lets Node
choose its heap limit. Save the file, switch to a tab that
[shows the TypeScript status widget](language-features.md#typescript-server-memory),
and run **Restart Language Server** from the Command Palette to apply the new
limit. You can also use **Restart TypeScript Server** on the TypeScript Server
settings page.

A positive integer in `FOGBOW_TSSERVER_MAX_MEMORY_MB` when Fogbow starts takes
precedence over the setting.

## Code style

The formatter selected for a JavaScript or TypeScript file determines which
sources apply. Each row lists its sources in order of precedence.

| Preference | When Prettier formats | When TypeScript formats |
| --- | --- | --- |
| Indentation size and tabs or spaces | Prettier config → EditorConfig as read by Prettier → Prettier defaults | EditorConfig → ESLint `indent` → `editor.tabSize` and `editor.insertSpaces` → defaults |
| Quotes | Prettier config → EditorConfig as read by Prettier → Prettier default | ESLint `quotes` → `codeStyle.quotes` → default |
| Semicolons, trailing commas and spaces inside braces | Prettier config → Prettier defaults | Matching ESLint rule → `codeStyle.*` → defaults |
| Spaces inside brackets | Prettier always leaves the insides of brackets unpadded | ESLint `array-bracket-spacing` → `codeStyle.spaceInsideBrackets` → default |
| Type-only imports | ESLint `@typescript-eslint/consistent-type-imports` → `codeStyle.typeOnlyImports` → default | Same |
| Import path style | `codeStyle.importPathStyle` → default | Same |

Prettier's defaults are two spaces per indent, double quotes, semicolons,
`all` trailing commas and spaces inside braces. In tabs mode, Fogbow uses the
editor's displayed tab width as its indent size. Import quotes use the same
quote preference as other strings. The TypeScript formatter has no option for
trailing commas. Prettier uses its own configuration when it formats.

For an ESLint style rule, an active `@stylistic` rule takes precedence over the
matching core rule. In untrusted folders, Fogbow uses EditorConfig and
settings. A sourced value from the settings registry shows **Fogbow settings**
when it differs from the registry default and **default** when it matches.

## Settings dialog

Open **TypeScript Server Settings…** from the Command Palette or the TypeScript
status menu to go straight to **Languages → TypeScript Server**. Use the
sidebar to open the other settings pages described below. The TypeScript page
shows the server's memory usage when available and the running heap limit. If
you save a different limit in `settings.json`, the page prompts you to restart.
From any tab, **Restart TypeScript Server** closes the dialog and applies the
saved limit. If no TypeScript-served tab is open, it stops the old session
and starts a new one when you next open a file it can serve.

Press Escape or click **Close** to dismiss the dialog. Click **Open settings.json**
or press ⌘, to open the editable settings file.

To change the heap limit, enter a whole number of megabytes from 1 to 65536
or choose **Automatic** to let Node set the limit. Click **Apply** or press
Enter in the memory field to save the setting. Use **Restart TypeScript Server**
to start a new server with the saved limit.

Open **Code Style…** from the Command Palette to see the active file’s effective
values and their sources. The read-only page is also available under
**Editor → Code Style** in the Settings dialog. See the
[Code Style page](format-and-lint.md#code-style-page) for project defaults and
configuration changes.

### Postfix Templates

Open **Postfix Templates…** from the command palette or choose **Completion → Postfix Templates** in Settings. Use the global checkbox to turn postfix completion on or off. Each template has a checkbox for its key and an expansion example. Use Up and Down to move between rows and Space to toggle the highlighted checkbox. Settings save to `settings.json` as you change them.

Open **Web Languages Settings…** from the Command Palette or the web
language server status menu. **Languages → Web Languages** shows the status
of CSS, HTML, Tailwind CSS and Stylelint. **Restart Web Language Servers**
restarts the web language sessions for open files. The status rows show any
discovery reason, including the CSS and HTML install command when the server
is missing. See [CSS and HTML language servers](language-features.md#css-and-html-language-servers).

### Debugger

Use **Settings → Debugger → Inline values** to show or hide variable values
while paused. The control saves `debugger.inlineValues`, which defaults to
`true`. See [Inline values](debugger.md#inline-values).

### Code Vision

The **Code Vision** page at the end of the Settings list controls usage and
implementation counts above TypeScript and JavaScript declarations. Its checkbox
saves `editor.codeVision.enabled` and updates open editors immediately.

## Bookmark bindings

Press F3 to toggle a bookmark on the caret line. Press ⌥F3 and choose 0–9 or
A–Z to give the line a mnemonic. Choosing its current mnemonic removes the
bookmark. Choosing a mnemonic used on another bookmark moves the shortcut to the
current line and leaves the other bookmark in place.

Press ⌃0–⌃9 to jump to a digit bookmark. For a letter, press ⌘F3 and then
the letter. Fogbow already uses ⌃G, ⌃R, ⌃T and ⌃V for other actions.
Show Bookmarks (⌘F3) also supports arrow keys and Enter for any bookmark.

macOS can claim ⌃digit for **Switch to Desktop N**. To use that digit in
Fogbow, change the shortcut in **System Settings → Keyboard → Keyboard
Shortcuts → Mission Control** or rebind the corresponding bookmark action in
`keymap.json`.

### Bookmarks tool window

Press ⌘2 to open or focus Bookmarks. In the panel, Enter opens the selected
bookmark, Delete removes it, and F2 or ⇧F6 edits the description. Escape
returns focus to the editor. In the Project tree, F3 toggles a file bookmark.

## TODO patterns

Open **Code Style…** from the Command Palette to reach the Settings dialog,
then select **TODO**. Enter a regular expression and click **Add Pattern**
or press Enter. New patterns ignore case by default. Use
**Case sensitive** to change a pattern or **Remove** to delete it. The built-in
case-insensitive TODO and FIXME patterns always match whole words.

To add the same pattern in `settings.json`, enter
`"todo.patterns": [{"pattern": "\\bNOTE\\b", "caseSensitive": false}]`.
An invalid expression shows an error and leaves the saved settings intact.
The TODO window rescans after a pattern change. Power Save Mode queues the
rescan until analysis resumes.

## Navigation Bar

Choose **View → Navigation Bar** to keep the bar visible. Press ⌥Home to focus
the current file crumb. On a Mac laptop, press fn⌥←. When the bar is off, the
shortcut shows it temporarily and hides it after you choose a file or symbol or
press Escape.

Use ← and → to move between crumbs, then press ↓ or Enter to open a dropdown.
Type to filter, use ↑ and ↓ to select an entry, and press Enter to open it. Use → to
enter a folder and ← to return to its parent listing when the filter is empty.
With a filter, ← moves the caret. Escape returns focus to the editor.

⌘↑ moves to the start of the document by default. To use the JetBrains macOS
shortcut for the Navigation Bar, add this entry to the `keymap.json` array.

```json
{"key":"cmd-up","action":"JumpToNavigationBar"}
```

## Scratch files

With a project open, press ⇧⌘N or choose **File → New Scratch File…**. Type to
filter the installed languages or choose **Plain Text**. Press Enter or click
to create and open the file.

Fogbow saves scratch files in `~/Library/Application Support/Fogbow/scratches/`.
It uses the first available name for the chosen extension, such as `scratch.ts`,
`scratch_1.ts`, or `scratch_2.ts`. Pickers and project diagnostics display paths
such as `Scratches/scratch.ts`.

In a trusted project, TypeScript and JavaScript scratch files use the existing
project server for completion and diagnostics. Imports from the project's
packages do not resolve from the scratch directory. Scratch saves are outside
the project's Local History.

## View modes

Choose **View → Enter Full Screen** or press ⌃⌘F for native macOS full screen.
View also offers **Distraction-Free Mode**, **Zen Mode**, and **Presentation
Mode**. Choose the checked mode again to exit it.

Distraction-Free Mode hides the toolbar, Navigation Bar, tool window stripes,
tool windows, status bar, tabs, and breadcrumbs. It centers the editor at up
to 960 points wide. A tool window shortcut such as ⌘1 can still show its side.

Zen adds native full screen. Presentation fixes the editor font at 24 points
and restores the prior session zoom on exit. Leaving native full screen also
exits Zen or Presentation.

Full Screen, Distraction-Free and Zen reopen with the project. Presentation
lasts for the current window session and reopens in Normal mode.

The same file that stores the dock layout (`layout/v1`) records the window's
view mode in `view.mode`. Supported values are `normal`, `full-screen`,
`distraction-free`, and `zen`. Distraction-Free also remembers native full screen
in `view.fullScreen`. Missing and unknown values open in Normal mode.

## Quick Switch

Press Control-backtick or choose **View → Quick Switch…**. Use a row's number
with an empty filter, or type to filter and use the arrow keys and Enter.
Numbers stay with their options while filtering. Escape goes back one level,
then closes the popup. The filter accepts Gõ Nhanh/Telex input.

- **Theme** selects System, Squall Light, or Squall Dark and saves the choice in `theme`.
- **View Mode** toggles Full Screen, Distraction-Free Mode, Zen Mode, or Presentation Mode.
- **Keymap** shows the bundled Default (macOS) keymap and opens `keymap.json` for edits.
- **Look** toggles `navigationBar.enabled`, `editor.breadcrumbs.enabled`,
  `editor.codeVision.enabled`, `editor.stickyLines.enabled`, and `editor.indentGuides`.

## Comments in TODO patterns

Adding or removing a pattern or changing its case sensitivity on the **TODO**
Settings page rewrites the whole `todo.patterns` array. This removes comments
inside the array. Place comments above the `todo.patterns` setting to keep
them when editing patterns in Settings.

## Settings dialog size

The Settings dialog scales with the window, and the page scrolls when its
content exceeds the available space.

## Frameworks

Open **Frameworks Settings…** from the command palette or choose **Frameworks** in the Settings sidebar.

## File Watchers

Open **File Watchers…** from the command palette or choose
**Tools → File Watchers** in Settings. A trusted project can edit and apply
its watcher rules from this page. [File Watchers settings](file-watchers.md#settings-page)

### Import aliases

In **Frameworks → Import aliases**, choose Automatic discovery or select one
project-relative bundler config in Manual mode. The selection is stored in
`.fogbow/resolve.json`. [Import alias resolution](alias-resolution.md)

## Scopes

Open **Scopes** in the Settings sidebar to add, duplicate, edit or remove named
sets of project files. A live count previews the selected pattern. Apply saves
the list to the project's configuration. [Named scopes](scopes.md)

## Python

Open **Python Settings…** from the command palette, or open **Settings** and
choose **Languages** → **Python**, below **Web Languages**. The interpreter
list shares the project selection with the Python status menu.

In a trusted folder, enter a conda environment path and choose **Apply** to
refresh the interpreter list. A relative path is resolved from the project.
Clear the field and apply it to remove the configured environment.

**Tools** shows the resolved locations and states of basedpyright, Ruff,
debugpy, and pytest. **Copy** copies a missing tool's install command.
The **Python language server enabled** and **Ruff enabled** switches control
their respective servers. **Reformat with Ruff on save** is off by default.

See [Python language server setup and restart](language-features.md#language-server).

## Rust

Changing `rust.analyzer.path` or `rust.analyzer.arguments` restarts rust-analyzer.
Leave the path empty to discover the server automatically. Use quotes around
arguments that contain spaces.

`rust.checkOnSave.command` selects `cargo check` or `cargo clippy` for diagnostics
on save. Set `rust.cargo.features` to feature names separated by spaces or commas,
or use `all` to enable all features. These two settings take effect in the
running server.

Enable `actionsOnSave.reformatWeb` to reformat Rust files with rust-analyzer
when saving with ⌘S.

Open **Settings → Languages → Rust**, choose **Rust Settings…** in the Command
Palette, or choose it from the Rust status menu. The page shows rust-analyzer's
status and offers **Copy** when an install command is available.

| Control | What to enter |
|---|---|
| Server path | An executable path. Relative paths start at the project root. Leave it empty for automatic discovery. |
| Server arguments | Arguments with shell-style quoting. |
| Check-on-save command | Choose `check` or `clippy`. |
| Cargo features | Names separated by spaces or commas. Enter `all` to enable all features. |

Select **Apply** or press Enter to save. Tab and Shift-Tab move through the
controls. While Gõ Nhanh has marked text, Enter and Tab commit the text, and
Escape cancels the marked span.

## Agents

Open **Settings → Tools → Agents** or search for **Agents Settings…** in the
Command Palette. In a trusted project, the page shows which executables Fogbow
found. Use **Copy** beside a missing agent's installation command.

| Control | What it changes |
| --- | --- |
| Default agent | Choose Claude Code, Gemini CLI, Codex, or a custom ACP agent for new chats. |
| Executable path | Set a path for Claude Code, Gemini CLI, or the Codex ACP adapter. Leave it empty for automatic discovery. |
| Custom ACP command and arguments | Set the executable and pass arguments with shell-style quoting. |
| Permissions | Choose **Ask** or **Full access** per agent. Changes apply to new sessions. Ask mode cannot override the agent's own allow rules. |

Select **Apply** to write the changed controls to `settings.json`. The Claude
stream-json and ACP integrations were built from their protocol sources and
tested with offline fixtures. Live CLI verification is pending.

See [Agent Chat](agent-chat.md) for sending prompts, reviewing requests and
reopening saved sessions.
