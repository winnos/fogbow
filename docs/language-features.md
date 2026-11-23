# Language features

Tempest uses a TypeScript language server for JavaScript and TypeScript
intelligence. Install and trust a server as described in
[folder trust and the language server](../README.md#folder-trust-and-the-language-server).
Editing remains available when language support is off.

## Commands and keys

These are default bindings. Change them in [keymap.json](settings.md#keymap);
tooltips show the effective bindings.

| Action identifier | Default | Effect |
|---|---|---|
| `ShowHover` | F1 | Show documentation and diagnostics at the caret |
| `SignatureHelp` | ⇧⌘Space | Show the signature of the current call |
| `GoToDefinition` | F12 or ⌘-click | Jump to the first definition |
| `GoToTypeDefinition` | ⇧⌘F12 | Jump to the symbol's type declaration |
| `GoToImplementation` | ⌘F12 | Jump to an implementation |
| `FileStructure` | ⇧⌘O | List the active file's symbols |
| `GoToSymbol` | ⌘T | Search for a workspace symbol |
| `NextProblem` | F8 | Visit the next problem of the highest severity present |
| `PreviousProblem` | ⇧F8 | Visit the previous problem of the highest severity present |
| `RestartLanguageServer` | Unbound | Restart from the Command Palette (⇧⌘P) |

Rest the pointer on a symbol to show its documentation. Diagnostics appear
first in the same card, followed by documentation when it arrives. Markdown
supports headings, emphasis, lists, quotes, code and links; code blocks wrap.
Only HTTP and HTTPS links open in the browser. Their tooltip shows the real
URL; other schemes are inert. Images are not fetched. A tall card scrolls.
The keyboard card follows the caret line and flips above it near the bottom.
Typing dismisses it and reaches the document. Escape dismisses an anchored
card or signature panel before closing an open find bar on a later Escape.

Signature help appears while typing a call. The active parameter is emphasised,
with its documentation before the call documentation. Multiple signatures show
a counter such as `2 of 3`; there is no overload-switching key. A later request
lets the server choose again. Marked text keeps the last panel content while
the composition is in progress.

After about 150 ms at a symbol, its usages are highlighted. Writes have a
stronger fill than reads; syntax colours stay visible, and find matches and
selections paint above usages. Moving within a marked usage keeps the marks.
Editing a marked word, including inserting at either edge, drops that word's
mark until fresh results arrive while the other marks follow edits. Multiple
carets and an occurrence-selection session suspend usage highlighting.

Type definition and implementation open a target list when several results
exist. F12 keeps its first-target behaviour. Jumps record a Back/Forward entry;
targets in `node_modules` open read-only. File Structure starts in document
order, indented by nesting, with the innermost symbol at the caret selected.
Typing filters by name and shows ancestors as secondary text. Workspace search
uses the server's order and shows each result's container and relative path
with line number. Enter jumps to a result; Escape closes the picker and keeps
the editor selection. An empty workspace query says `Type to search symbols`.

Next and Previous Problem visit only the highest severity present, in file
order, wrapping at either end. Errors take priority over warnings, then
information and hints. Problems at the same start are one stop. These commands
commit a composition first, collapse multiple carets and add no Back/Forward
entry. The widget at the editor's top right counts errors and warnings; clicking
a count goes to the next problem. Its chevrons go backward and forward. A zero
count stays visible beside a nonzero count; both zero hides the widget.
Scrollbar marks locate errors, warnings and information, with no hint marks,
click action or tooltip. Deprecated text is struck through while retaining
its diagnostic underline.

## Settings

All three settings default to `true`; see [settings.json](settings.md#settings).

| Key | Effect when false |
|---|---|
| `editor.hover.enabled` | Disable pointer documentation; F1 and diagnostic hover remain available |
| `editor.parameterHints.enabled` | Disable automatic signature help; the manual command remains available |
| `editor.usageHighlight` | Clear usage marks and stop automatic usage requests |

## Availability and server failures

| Situation | Behaviour |
|---|---|
| No server | Language commands are disabled; no documentation, signature or usage results appear. Without diagnostics, problem commands and the widget are unavailable. |
| Slow server | Cards, marks and jumps wait for results. Structure shows `Loading symbols…`; workspace search shows `Searching…` after 200 ms. Moving or editing discards stale results. |
| Stopped server | Cards, signature help, usages and that server's diagnostics clear. An open symbol picker stays open with `Symbols unavailable`; after recovery, typing another workspace query requests again. |
| Missing capability | The corresponding feature is disabled or sends nothing. Problems follow diagnostics rather than a separate capability. |
| Read-only file | Hover, usages, navigation, structure and problems work. Signature help is manual. Workspace search is independent of the document. |
| Large file | Document language features and diagnostics are off; workspace search still works with a connected server. |

A failed symbol request also shows `Symbols unavailable` for a timeout or
remote error; an empty successful list says `No matching symbols` or
`No symbols in this file`. Failed hover, signature and jump requests do not
open a dialog. A jump applies only while its original document, caret and
server are still current.

The server retries automatically once after a crash. Run **Restart Language
Server** from the Command Palette to start a fresh session and reattach open
documents with their current, unsaved text. Restart is available once folder
trust is decided and a session exists, including a missing or stopped server;
it is disabled during an earlier shutdown or after quitting starts.

## Limits

Documentation parsing reads at most 16,384 bytes across the sections of one
answer and shows at most 16,384 bytes (about 16 KB). It keeps at most 1,000
lines; truncation ends with `…`. Markdown deeper than 16 levels, or over the
1,000-marker parsing budget, falls back to plain text. These bounds keep long
or deeply nested server documentation responsive.

Usage answers keep at most 20,000 ranges. File Structure keeps at most 50,000
symbols and adds the disabled row `First 50000 symbols` if truncated.
Workspace search keeps at most 500 results in server order. Large-file mode
starts above 20,000,000 bytes; see [large files](../README.md#large-projects-and-measurements).
