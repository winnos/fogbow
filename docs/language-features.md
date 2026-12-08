# Language features

Syntax highlighting and language features vary by file type. Some features
use local syntax. Others require a language server or project tool.
Editing remains available when language support is off.

Fogbow uses a TypeScript language server for JavaScript and TypeScript
intelligence. See [folder trust and language tools](getting-started.md#folder-trust-and-the-language-server)
for installation and folder-trust setup.

## Commands and keys

These are default bindings. Change them in [keymap.json](settings.md#keymap);
tooltips show the effective bindings.

| Action identifier | Default | Effect |
|---|---|---|
| `ShowHover` | F1 | Show documentation and diagnostics at the caret |
| `SignatureHelp` | ⇧⌘Space | Show the signature of the current call |
| `TriggerCompletion` | ⌃Space | Request suggestions at the caret |
| `GoToDefinition` | F12 or ⌘-click | Jump to the first definition |
| `GoToTypeDefinition` | ⇧⌘F12 | Jump to the symbol's type declaration |
| `GoToImplementation` | ⌘F12 | Jump to an implementation |
| `FileStructure` | ⇧⌘O | List the active file's symbols |
| `GoToSymbol` | ⌘T | Search for a workspace symbol |
| `NextProblem` | F8 | Visit the next problem of the highest severity present |
| `PreviousProblem` | ⇧F8 | Visit the previous problem of the highest severity present |
| `RestartLanguageServer` | Unbound | Restart the TypeScript session from the Command Palette (⇧⌘P) when the active tab [shows the TypeScript status widget](#typescript-server-memory) |
| `ShowContextActions` | ⌥Enter (Alt+Enter) | Show quick fixes and intentions at the caret |
| `RefactorThis` | ⌃T (Ctrl+T) | List available refactorings at the caret |
| `RenameSymbol` | ⇧F6 | Rename the symbol at the caret across the project |
| `ExtractVariable` | ⌥⌘V | Extract into the innermost available scope |
| `ExtractConstant` | ⌥⌘C | Extract into the outermost available scope |
| `ExtractFunction` | ⌥⌘M | Extract a function and choose a scope when several are available |
| `InlineSymbol` | ⌥⌘N | Inline a variable when TypeScript offers the edit |
| `MoveFile` | F6 in Project Tree | Move the selected file or folder |
| `CopyFile` | F5 in Project Tree | Copy the selected file or folder |
| `SurroundWith` | ⌥⌘T | Wrap the selection or current line in script files |
| `Generate` | ⌘N in a script editor | Open the Generate popup |
| `ImplementMembers` | ⌃I | Choose interface and abstract members to implement |
| `OverrideMethods` | ⌃O | Choose inherited methods to override |
| `IntroduceField` | ⌃⌥F | Introduce a class field from an expression |
| `ChangeSignature` | ⌘F6 | Change a signature and update its callers |
| `SafeDelete` | ⌘⌦ | Check usages before deleting a declaration or Project tree file |
| `ExtractComponent` | Unbound | Extract a JSX selection into a React component |
| `ConvertToFunctionComponent` | Unbound | Convert a supported React class to a function component |
| `ConvertToClassComponent` | Unbound | Convert a hook-free React function to a class component |
| `RestartWebLanguageServers` | Unbound | Restart web servers from the status menu or Command Palette (⇧⌘P) |

Rest the pointer on a symbol to show its documentation. Diagnostics appear
first in the same card, followed by documentation when it arrives. Markdown
supports headings, emphasis, lists, quotes, code and links; code blocks wrap.
Fenced code blocks tagged with a supported language or file extension get
syntax highlighting within the view's Markdown size limit.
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

## Call Hierarchy and Recent Locations

With the caret on a supported symbol, choose **Call Hierarchy** (⌃⌥H).
Switch between **Callers** and **Callees** and expand a symbol to load related
calls. Select a result to see its call sites in the preview when visible.
Press Enter to jump to the symbol itself on the root row or to the first
call site for a caller or callee row.

Open **Recent Locations** (⇧⌘E) and type to filter by snippet or path.
Turn on **Show changed only** to list edit locations. Press Enter to jump
to the selected entry. With the search field empty, press Backspace to
remove the selected entry from the history.

## Structure tool window

Open **Structure** (⌘7) to keep the outline visible while you edit. Use the
filter to narrow the tree. **Autoscroll** follows the caret, **Sort A–Z**
sorts symbols by name, and **Fields** shows or hides fields where available.
For a quick jump from a popup, use **File Structure…** (⇧⌘O).

## Completion

Completion works in JavaScript, TypeScript, JSX and TSX. By default,
`editor.completion.auto` is `true`: typing an identifier requests suggestions
after `editor.completion.delay` milliseconds of idle typing (default 50,
integer range 0–1000). Server trigger characters, such as `.`, request
immediately. Setting automatic completion to `false` still allows
`TriggerCompletion` (⌃Space or the Command Palette). Changing the delay
cancels an armed request; disabling automatic completion closes an automatic list.

Typing narrows the list while the caret stays in the word. Moving outside it,
typing punctuation other than a trigger, or deleting a previously nonempty
query closes it. The query is at most 256 bytes. Suggestions show their kind,
matching characters, details and any deprecation strike. The selected item's
resolved documentation appears beside the list when available. A manual empty
answer shows `No suggestions`; an automatic empty answer stays hidden.

With suggestions showing, ↑ and ↓ wrap through rows; Page Up and Page Down
move by up to 10 rows and stop at the ends. Enter or Tab accepts; a left click
on a row also accepts. Rebinding `InsertNewline` or `Indent` moves their accept
behaviour to the new binding. Escape closes completion while keeping signature
help, the find bar, other carets and a snippet session. Later Escape presses
follow the existing editor order. Typing continues in the editor; the popup
does not take focus. The `No suggestions` row accepts nothing and leaves
editor keys available.

Only committed input triggers or filters completion. While IME text is marked,
an open list keeps its rows, selection and position; no completion request,
re-filter or resolve runs, and input-method keys remain with the input method.
A commit through `unmark_text` (including a click or editor action that commits
the composition) never opens the list. An ordinary committed text insertion
can trigger it. Clicking a row during composition commits the text, closes
the list and accepts nothing.

Accepting a function can insert a call snippet with argument placeholders.
The first placeholder is selected: typing replaces it, Tab visits the next
stop and Shift-Tab the previous one. Repeated placeholders are selected
together, so typing updates every mirror. The final stop ends the session.
Deleting all the text of directly adjacent mirrors such as `$1$1` merges
their carets at the same position and ends the session. A completion whose
replacement spans both mirrors can also merge their selections and end the
outer snippet session.
Escape, Undo, Redo, leaving the document, editing outside the stops or breaking
the complete mirror selection also ends it; redo does not restart it.
With completion open, Tab accepts a suggestion before stepping a snippet.
The existing `editor.autoClosingBrackets` setting controls tracking of empty
inserted pairs for typing over the closer. At a JSX or TSX tag name immediately
after `<` or `</`, a server call snippet beginning with the item's label and
`(` inserts the plain label, with any valid import, and starts no snippet.
The pinned server may give no call snippet for an already imported alias.

Snippet syntax supports numbered stops, nested defaults, repeated indices,
first-choice defaults and variable defaults. It has no transformations,
choice menu, user snippet sets or nested sessions. Input and expanded output
are bounded at 65,536 bytes, nesting at 16 levels, and expansion work at
65,536 steps. Invalid or over-budget snippets insert their original text
literally without stops. If any stop would need more than 1,000 selections,
the text is inserted at all participating carets without starting a session.

An unimported symbol can add its import in the same undo step as its insertion.
TypeScript auto-imports use the file’s effective quote, type-only import and
import path preferences. In TypeScript 5.9.3, completion items retain the import
path from when the list opened. Changing the import path style closes the list
so the next list uses the new preference. Quote and type-only changes apply
when an item in the open list resolves.
Resolve is asynchronous; accepting waits at most 300 ms, and another key or
command flushes the pending accept first. If resolve fails, times out, becomes
stale or is interrupted, the known insertion applies without an import and is
never rewritten later. Additional edits are kept as one set: invalid ranges,
overlaps, touching a main replacement, more than 64 edits or more than 65,536
bytes of added text reject the whole set while keeping the main insertion.
Edits before the completion word invalidate the original resolve context and
cause a fresh request; a fast accept may therefore insert only the known text.

With several carets, the popup anchors at the primary. An empty secondary
caret receives the same replacement only when its relative replacement range
is in bounds, has grapheme boundaries, contains exactly the primary's replaced
text and does not overlap an earlier participant. Other secondary carets and
nonempty selections are skipped and keep their text and selection, shifted
by the transaction. Imports apply once. Snippet stops span all participating
carets, subject to the selection limit above. If completion skips any caret,
it inserts the snippet defaults without starting a session and logs the reason.

Each answer retains at most 20,000 items and 8 MiB of item text in server order.
Labels, filter text and label details are cut to 512 bytes on character
boundaries; details to 4,096 bytes and documentation to 16,384 bytes.
Items with insertion or main-edit text over 65,536 bytes are dropped.
Without a ready server or completion capability, completion sends no request.
A stopped server clears its list; a restart must become ready again.
Read-only and large-file buffers disable both automatic and manual completion.
Editing remains available when the server is absent or slow.

## Refactoring and intentions

Press ⌥Enter in the editor or click the lightbulb next to the caret line to
open **Show Context Actions**. Quick fixes appear first, followed by intentions.
Type to filter, use ↑ and ↓ to see the selected change, and press Enter to
apply it or open its multi-file preview. The lightbulb appears next to the
line's text when actions are available. Inside the Find field, ⌥Enter still
selects all matches and ⌥⌘C toggles Match Case.

Press ⌃T to open **Refactor This**. Type to filter the results. With an empty
filter, press a number from 1 through 9 once the results settle.
The **Refactor** menu enables its commands
according to the current selection. TypeScript can offer extract variable,
constant, function, type alias or interface, inline variable, default and
named export conversion, parameters to a destructured object, and rewrites
such as converting an arrow function to a function expression and back.
Inline function is unavailable. Type alias and interface extraction work
from a type literal.

When `eslint.enabled` is on in a trusted project, the action popup uses the
same project-local ESLint worker as Problems. Fixes and suggestions for the
caret line appear after the TypeScript rows.
**ESLint: Fix all auto-fixable problems** previews fixes across the active file.

Press ⇧F6 on a symbol to select its name and edit matching occurrences in
the active file together. Enter requests the rename across the project and
Escape restores the original name. Press ⇧F6 again to open a dialog with
**Rename** and **Preview** buttons.

In the **Project Tree**, use **Rename**, **Move** (F6) or **Copy** (F5) on the
selected file or folder. Move and Copy take an existing destination folder
inside the project, and Copy also takes a name. With a ready TypeScript
server, Rename and Move update affected imports and Copy updates relative
imports inside the copy. Fogbow reports when it cannot update imports.
Drag-and-drop move is unavailable.

**Refactor Preview** groups edits by file and shows the selected diff. Clear
a file or edit checkbox to exclude it, then choose **Do Refactor**. A
confirmation conflict offers **Refactor Anyway** and **Cancel**. Blocking
conflicts prevent application. If a file changes while the preview is open,
use **Refresh** to recheck it. Escape returns focus to the editor and keeps
the preview open. Choose **Cancel** or press ⌘. to close it.

Use ⌘Z to undo the applied changes across all affected files in one step.
If a file changed after the refactoring, **Undo Others** can restore the
members that still match. Unopened files are written to disk. Previously
clean open files save automatically, skipping save-time whitespace cleanup
until the next manual save. Already-dirty tabs stay unsaved.

## Settings

The following three settings default to `true`; completion settings are
described above. See [settings.json](settings.md#settings).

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

The TypeScript server retries automatically once after most crashes. When the
active tab [shows the TypeScript status widget](#typescript-server-memory), run
**Restart Language Server** from the Command Palette to start a fresh TypeScript
session and reattach open documents with their current, unsaved text. The command
also requires a folder trust decision and a session, including a missing or
stopped server. It is disabled during an earlier shutdown or after quitting starts.

## Limits

Documentation parsing reads at most 16,384 bytes across the sections of one
answer and shows at most 16,384 bytes (about 16 KB). It keeps at most 1,000
lines; truncation ends with `…`. Markdown deeper than 16 levels, or over the
1,000-marker parsing budget, falls back to plain text. These bounds keep long
or deeply nested server documentation responsive.

Usage answers keep at most 20,000 ranges. File Structure keeps at most 50,000
symbols and adds the disabled row `First 50000 symbols` if truncated.
Workspace search keeps at most 500 results in server order. Large-file mode
starts above 20,000,000 bytes; see [large files](getting-started.md#large-projects-and-measurements).

## Optimize Imports

Press ⌃⌥O or choose **Edit → Optimize Imports** in a writable JavaScript or
TypeScript editor with a ready language server. Fogbow asks the server to
remove unused imports, then sort and merge the remaining imports. With a
server that only offers sorting and merging, Fogbow runs that pass alone.
The command edits the active file and one Undo restores the original imports.

## JSON diagnostics and schemas

The editor validates JSON, JSONC and JSON5 in the background after a short
pause in typing. Syntax and schema diagnostics use the same editor marks,
problem counts and navigation as TypeScript diagnostics. Restarting the
language server clears the diagnostic store and revalidates open JSON files.

The last file-status segment shows the schema name and its source on hover.
A file without an associated schema shows **No schema**. An unbundled remote
`$schema` shows **(offline)** with an informational diagnostic. Schema
resolution uses the local catalog and local files. In an untrusted project,
a document's local `$schema` and its local references must stay within the
canonical project root.

Above 2 MiB, validation runs syntax checks only. Each JSON producer batch
publishes at most 1,000 diagnostics, with syntax errors taking precedence.
Large-file mode and invalid UTF-8 disable JSON validation. See the
[dialect table](json.md#analyze-one-document-snapshot) for file associations.

A document's `$schema` takes precedence over ordered `json.schemas` mappings
in user settings and the built-in associations. Map a file glob to an
absolute path, a `~/` path, an HTTP(S) URL or a catalogue short name. Fogbow's
own settings and keymap paths have schemas generated from their registries.
See [editor schema associations](json.md#editor-schema-associations).

With a resolved schema, the editor suggests keys and values such as enums and
booleans. Type `"`, `:` or a space immediately after `:` to trigger suggestions.
Press Ctrl+Space to request the list at the caret. The documentation panel
shows the schema description, and the list marks deprecated suggestions.

Hover over a key or value, or press F1 with the caret on it, to read its schema
description. Completion and hover work offline with the resolved schema in
JSON, JSONC and JSON5 files up to 2 MiB.

## Inlay hints

In TypeScript and JavaScript, the running language server can show inline
parameter names beside literal arguments, inferred variable types, inferred
function return types, and inferred enum member values. By default, parameter
names, return types, and enum values are on.

Use the `editor.inlayHints` [settings](settings.md#settings) to choose which
kinds appear or to turn them all off. Save the settings to refresh hints in
the open editor. **Toggle Inlay Hints** in the Command Palette hides or
restores the configured hints for the current session without changing
`settings.json`.

## Type info

In TypeScript and JavaScript, press **Ctrl+Shift+P** or choose **Type Info**
from the Command Palette to see a symbol or expression's type. With one
expression selected, the editor anchors the card at the start of the selection
and queries a position within the expression, such as the property in a member
access. Type Info needs a running language server.

The card shows the first code block in the server's hover response with syntax
colouring. When there is no type to show, it says **No type information**.
Press **Escape**, move the caret, make an edit, or switch tabs to dismiss it.

## Quick Definition

Press **⌥Space** or **⌘Y** in the editor, or choose **Quick Definition** from
the Command Palette, to read the definition at the caret. The source preview
shows the path and line number, with syntax colouring and the target name
highlighted. Open files use the current editor contents, including unsaved
edits. When the language server has no definition, the popup says **No
definition found**.

Scroll with the wheel, ↑ and ↓, Page Up and Page Down, or Home and End. Press
**Escape** or click outside the popup to close it. Typing or moving the editor
caret also dismisses it. Use **⌘Y** if macOS or your input method reserves
**⌥Space**.

When there are several definitions, the header shows the current definition
and the total. Use **Tab** or **Shift+Tab**, or click the next or previous
chevron, to cycle through them. Press **Enter** or click **Open** to jump
to the shown definition in the editor. Use **Back** (⌘[) to return to the
original caret.

## Member navigation

In JavaScript and TypeScript, press **Ctrl+Shift+Up** or **Ctrl+Shift+Down** to
move each caret to the previous or next member name. Stops include nested
declarations, methods, class fields, interface properties, and `const` or
`let` declarations initialized with functions. Movement stops at the first
and last members. Member navigation works without a language server.

Choose **Select to Previous Member** or **Select to Next Member** from the
Command Palette to extend each selection from its original anchor.

## Block and bracket navigation

Press **Ctrl+Option+[** or **Ctrl+Option+]** to move to the start or end of
the enclosing brace pair. Repeat the shortcut to move to the next enclosing
pair. Movement stops at the outermost pair.

Add **Shift** to either shortcut to extend each selection from its original
anchor. Press **Shift+Command+M** or **Shift+Command+\\** to go to the matching
parenthesis, square bracket, or brace. The editor uses the syntax tree when
available and a bounded text scan otherwise.

## Complete Current Statement

Press **Shift+Command+Enter** in JavaScript or TypeScript to close missing
parentheses, brackets, or braces. Fogbow uses the file’s effective semicolon
rule. In Auto, it detects the convention from existing statements. The caret
moves to the next line, indented inside a newly opened block.
One undo restores the changes at all carets.

With the completion popup open, the same shortcut accepts the selected item
before completing the statement. One undo reverses both changes.

In other file types the shortcut opens a line below. In JavaScript and TypeScript,
the shortcut leaves the text as it is if a current syntax tree is unavailable
when the command runs.

## Highlighting level

In a JavaScript, TypeScript or JSON file, choose a highlighting level from the
Command Palette, or open the level menu by clicking the status-bar icon or
pressing **⌘⌥⇧H**. The menu marks the current level. The status bar shows a
label next to the icon for **Syntax Only** and **None**. **All Problems**
shows available diagnostics. **Syntax Only** shows syntax errors and hides
TypeScript server and ESLint diagnostics.
**None** hides all diagnostics and keeps syntax colours.

The editor, diagnostic hover, error stripe, Problems rows and counts, and
**F8** and **Shift+F8** use the visible diagnostics. **Syntax Only** and
**None** also hide compiler results for the file in **Project Errors**,
including when the file is closed. Returning to **All Problems** shows held
diagnostics without reopening the file.

JavaScript, TypeScript, JSX and TSX have local parse diagnostics labeled
**Syntax** in Problems. New syntax errors appear after a 300 ms pause in
typing. Fixed errors disappear as soon as the next parse finishes.

**Syntax Only** and **Power Save Mode** show these local errors. In **All
Problems** they also appear while the TypeScript server starts or is unavailable,
including in untrusted folders. The first TypeScript publish for a file takes
over, even if it is empty. Restarting the server restores local errors until
the new server publishes. **None** hides them.

## Power Save Mode

Choose **Power Save Mode** from the File menu, Command Palette or status-bar
highlighting menu. Fogbow saves the choice per project. While it is on, the
status bar displays **Power Save** and shows only the dimmed icon for the
highlighting level. Click the **Power Save** indicator to turn the mode off.

Power Save pauses inlay hints, usage highlighting, automatic context-action
checks, automatic completion and signature help, and pointer-idle
documentation. **Syntax Only** and **None** also pause inlay hints, usage
highlighting, and automatic context-action checks for the current file.

Under Power Save the outline, breadcrumbs and structure update on save.
Fogbow can still load the first outline for a document. File Structure
can request the current symbols at any time.

Go to Definition, **Ctrl+Space** completion, Reformat Code, Show Context
Actions, Signature Help, and **F1** documentation stay available. The
TypeScript server still analyses every open file after each edit. Power Save
stops Fogbow's own background requests.

## TypeScript server memory

The TypeScript status widget appears while the active tab is a JavaScript or
TypeScript file (`.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts`), or a
Vue file with language features available in a trusted folder with
`frameworks.vue.languageServer` enabled, `@vue/typescript-plugin` loaded,
and Power Save off. On other tabs, or with no tab open, the left status-bar
slot is empty and the TypeScript menu is unavailable. The Rust, Python and
web status items describe their own servers.

On macOS the TypeScript status widget shows the resident memory of the server
and its wrapper. Fogbow samples their process group every five seconds while
the server is ready. The status bar rounds readings to 10 MB below 1 GB and to
one decimal place from 1 GB onward. Hover for the TypeScript and wrapper totals and
the active heap limit. The readout uses a warning colour when the group's
resident memory reaches 85% of a configured limit.

Click the TypeScript widget and choose **Restart Language Server** to apply
a changed heap limit. The tooltip shows **Memory limit changed · restart to
apply** while the running server is using the previous limit.

When a tsserver child exits unexpectedly under `typescript-language-server`
6.1.0, the wrapper reports the exit code and signal on stderr. It throws before
its asynchronous log writer can send the queued `window/logMessage` exit line.

When Fogbow detects an out-of-memory stop, it skips the automatic retry and
uses the TypeScript status widget to show the limit that was in use. The notice
follows the widget’s tab visibility and reappears when you return to a tab that
shows the widget. Click **Restart with N MB** to save the higher limit and
restart. Click the notice text to open the menu with **Restart with More
Memory** and **Restart Language Server**. The latter applies the configured
limit as usual. The Command Palette also offers **Restart TypeScript Server
with More Memory** from any tab when a higher limit is available. If no
TypeScript-served tab is open, the restart stops the old session and starts
a new one when you next open a file it can serve.

The next limit is the first higher value in 3072, 4096, 6144, 8192, 12288 and
16384 MB that fits within half the Mac’s physical memory. Auto starts from 4096
MB on this ladder. If no higher value fits, the notice says the server is already
at the largest limit for this Mac. A positive `FOGBOW_TSSERVER_MAX_MEMORY_MB`
fixes the limit and hides the button. If Fogbow cannot save the new limit, hover
over the notice on a tab that shows the TypeScript widget to see the reason.

## Surround With

In TypeScript, JavaScript, TSX or JSX, press ⌥⌘T or choose **Surround With…**
from **Edit** or the editor context menu. Type to filter, then use the arrow
keys and Enter. With an empty filter, press the digit beside a wrapper.

| Key | Wrapper |
|---|---|
| 1 | if |
| 2 | if / else |
| 3 | try / catch |
| 4 | try / finally |
| 5 | for |
| 6 | Block |
| 7 | Parentheses |
| 8 | Template literal |
| 9 | Region |
| 0 | JSX element (TSX and JSX) |

Block wrappers and regions use whole lines containing complete statements.
Place the caret on a statement to wrap its line or select across several
lines. Block wrappers indent the body using the file’s indentation settings.
Parentheses and template literals use the exact selection. In JSX children,
select text or complete child nodes, or place the caret on a child’s line.
The JSX wrapper selects both tag names for linked editing. Tab moves between
editable stops. One Undo restores all sites wrapped by the command.

## Postfix completion

In a JavaScript, TypeScript, JSX or TSX file with completion available, type a dot after an expression and start typing a template key. Template rows share the completion popup with language-server suggestions. An exact template key ranks above a longer fuzzy match. A real member with the same key ranks first on a tie.

Press Tab or Enter on a template row to expand it. When several expressions end at the dot, the expression chooser highlights the selected range. Use the arrow keys and Enter to choose. Matching carets expand together when each location supports the chosen template. Each expansion uses that line’s indentation and is undone in one step. Tab moves through editable snippet stops and then to the final caret position.

Statement templates apply to whole expression statements. In other positions, Fogbow offers expression templates that fit the syntax. Power Save pauses automatic completion. Invoke completion manually to see templates while Power Save is on. Open **Completion → Postfix Templates** in Settings to enable or disable templates.

| Key | Example |
|---|---|
| `.if` | `ready.if` → `if (ready) { … }` |
| `.not` | `ready.not` → `!ready` |
| `.for` | `items.for` → `for (const item of items) { … }` |
| `.forof` | `items.forof` → `for (const item of items) { … }` |
| `.const` | `result.const` → `const value = result;` |
| `.let` | `result.let` → `let value = result;` |
| `.return` | `result.return` → `return result;` |
| `.log` | `result.log` → `console.log(result);` |
| `.await` | `request.await` → `await request` in an async function or at module top level |
| `.par` | `value.par` → `(value)` |
| `.typeof` | `value.typeof` → `typeof value` |
| `.notnull` | `user.notnull` → `if (user !== null) { … }` |
| `.null` | `user.null` → `if (user === null) { … }` |
| `.undefined` | `user.undefined` → `if (user === undefined) { … }` |
| `.else` | `ready.else` → `if (!ready) { … }` |
| `.forin` | `record.forin` → `for (const key in record) { … }` |
| `.fori` | `items.fori` → `for (let i = 0; i < items.length; i++) { … }` |
| `.var` | `result.var` → `var value = result;` |
| `.arg` | `value.arg` → `fn(value)` |
| `.new` | `Widget.new` → `new Widget()` for an identifier or member expression |
| `.spread` | `[items.spread]` → `[...items]`. Also works inside arguments and object literals. |
| `.as` | `value.as` → `value as Type` in TypeScript and TSX |
| `.switch` | `kind.switch` → `switch (kind) { … }` |
| `.throw` | `error.throw` → `throw error;` |
| `.instanceof` | `value.instanceof` → `value instanceof Type` |

## Generate

The Generate popup opens with ⌘N while a writable JavaScript, TypeScript,
JSX or TSX editor has focus. It is also available from **Edit → Generate…**.
In the Project tree and tool windows, ⌘N still opens New File.

| Row | Availability and result |
|---|---|
| **Constructor** | Uses the checked instance fields. TypeScript fields need annotations. A derived class starts with a `super()` argument stop. The row is disabled when a constructor already exists. |
| **Getter** and **Setter** | Use the checked fields with an `_` or `#` prefix. The generated name drops the prefix. Readonly fields have no setter. When available, TypeScript supplies the type of an unannotated setter parameter. |
| **Getter and Setter** | Uses TypeScript's accessor refactoring for each checked field in one workspace edit. A readonly field gets a getter. |
| **Implement Members** · ⌃I | Uses TypeScript's implement-interface and inherited-abstract-member quick fixes. It can query those fixes without visible diagnostics. The checklist includes only the members supplied by the fixes. |
| **Override Methods** · ⌃O | Resolves the base declarations with TypeScript and lists inherited instance methods. Already declared, abstract, private and static methods are omitted. Selected methods forward arguments to `super` and preserve protected visibility and overloads in TypeScript. |
| **Test File…** | Opens an existing counterpart, including a matching `.spec` file or a file in `__tests__`. Otherwise it creates a sibling `<name>.test.<ext>` with a skeleton for the detected runner. The row is disabled when creation needs a runner the project does not declare or install. The row is hidden in test files. |

Use Space to toggle a member, ⌘A to select all enabled members or ⇧⌘A to
clear the selection. Enter inserts the checked members. Escape returns to
Generate. Undo applies to the whole insertion. A generated test file is a
workspace edit. Press ⌘Z and confirm to move it to Trash.

Computed or unresolved base classes cannot list overrides. Server-backed
rows show a reason when the server is unavailable. Outside a class the
popup shows Test File… when relevant. When no row applies, it shows
**Nothing to generate here**.

## Introduce Field

Select an expression inside a JavaScript, JSX, TypeScript or TSX class.
Press ⌃⌥F or choose **Introduce Field…** from **Refactor → Refactor This…**
under **More Refactorings**. The command is also in the Refactor menu.
⌘⌥F opens Replace.

Use ↑ and ↓ to move across option groups and ←, → or Space to change the
value. Enter applies the edit and selects the new name for linked editing.
Enter again confirms the rename. Escape closes the options without applying
or exits linked editing. One ⌘Z restores the file after the edit and rename.

| Option | When it applies |
|---|---|
| **Field declaration** | The expression must be available outside the method. A static member introduces a static field here. |
| **Constructor** | The expression must be available outside the method. This choice is disabled for field initializers. A new constructor in a derived class forwards its arguments to `super` before assigning the field. |
| **Current method** | The selected occurrences must share a statement block in the current method. TypeScript needs a type from quick info on an identifier or member access. |
| **This occurrence / All N occurrences** | All matches include expressions with the same syntax and text apart from whitespace in the enclosing class and receiver context. Expressions using method locals or parameters match only in that method. |
| **Visibility / readonly** | TypeScript defaults to private. Choose protected, public or omit the modifier. The current-method option disables readonly. JavaScript omits both controls. |

The introduced name starts with a unique suggestion. An existing class
member's name is refused inline while renaming the introduced field.

## Change Signature

Place the caret on a function, method, const arrow function, constructor or
direct call in a JavaScript, JSX, TypeScript or TSX project. Press ⌘F6 or
choose **Change Signature…** from the Refactor menu or **More Refactorings**
in **Refactor This…**.

Edit the name, then add, remove or reorder parameter rows. Use Tab and ⇧Tab
to move between cells and ⌥↑ or ⌥↓ to move the focused row. TypeScript adds
type fields and allows changes to the return type. Leave the return type
empty to keep the existing annotation or inference. Constructor names and
return types are fixed.

A new parameter needs a default or a value to pass at call sites. Calls
omit a trailing default and use `undefined` to keep an earlier default
when a later argument is supplied. The dialog warns when a required
parameter follows an optional parameter or default. It shows the proposed
signature below the table. Enter opens the preview and Escape closes the
dialog. With Gõ Nhanh or Telex active, Enter, Escape and Tab act on the
composition first.

**Refactor Preview** shows edits to the declaration, its existing JSDoc
`@param` rows and its callers, including unopened files. Spread arguments,
`.call` / `.apply` / `.bind`, callable values, dynamic access, tagged templates,
JSX uses, related overriding or implementing methods and implicit subclass
constructors appear as conflicts. These sites keep their original text.
Choose **Do Refactor** and review the conflict confirmation if shown. One
workspace Undo restores the files together.

The command needs a ready TypeScript server and a declaration in project
source. It refuses library declarations, overloads, rest parameters and
destructured or explicit `this` parameters. A truncated reference list
also stops the refactoring.

## Safe Delete

Place the caret on the name of a JavaScript or TypeScript function, class, single variable
declaration, type alias, interface, enum, class member or parameter. Press ⌘⌦, choose
**Refactor → Safe Delete…**, or choose **Safe Delete…** under **More Refactorings** in
**Refactor This…**. Fogbow checks references and removes an unused declaration and its local
export entries. Removing a parameter uses the Change Signature engine to remove the corresponding
arguments at call sites. Refactor Preview shows callers that need manual updates.

**Usages detected** shows the usage and file counts. **View Usages** opens the results in the Find
dock. **Search in comments and strings** is available after code usages are found. Space toggles
that search. Tab moves through the controls, Enter activates the focused control and Escape
cancels. Cancel is focused when the dialog opens. **Delete Anyway** applies the edit. One editor
Undo restores the workspace edit.

In the Project tree, select a JavaScript or TypeScript file and press ⌘⌦ or choose **Safe Delete…**
from the context menu. Fogbow searches project scripts, including open edits, for imports,
re-exports, literal dynamic imports and `require` calls. It resolves relative module paths and
configured aliases. The dialog lists importers using project-relative paths. If a check is
incomplete, Fogbow shows the reason and waits for **Delete Anyway** or **Cancel**.

Save pending edits to the selected file before deleting it. Safe Delete moves it to Trash and
records a Local History snapshot. Press ⌘Z in the Project tree, then confirm to restore the file.
Undo restores the original Trash item when available and restores the recorded bytes when the
item is gone. Press ⇧⌘Z in the Project tree and confirm to move the file to Trash again. Use
**Move to Trash** for folders.

## React refactorings

In a TSX or JSX editor, press ⌃T and choose a command under **More Refactorings**. All three commands show
their edits in **Refactor Preview**. After Apply, press ⌘Z once to undo the workspace edit.
Undo also moves a newly extracted file to Trash.

### Extract Component

Select a complete JSX element, fragment or run of sibling JSX children. Choose
**Extract Component…**, enter a PascalCase name and choose **Functional** or **Class**. The
new definition goes above the enclosing component. To put it in a separate file, select
**Create in a separate file** and edit the project-relative path if needed. The new file
defaults to the source folder and uses the source extension.

The component receives the referenced local variables, parameters, props, state values and
arrow-property handlers as props. The original JSX key stays on the replacement element.
TSX prop types come from TypeScript hover when available and use `any` when the type is
unavailable or incomplete. JSX uses no type annotations.

An incomplete selection, a hook call, an instance method or another unsupported instance
reference, a written captured value or a nested JSX key can cause a refusal. The name must be
unused in the file. A non-exported module dependency or a dependency that cannot be imported
disables extraction to a separate file. That destination must resolve to a new source file
within the project.

### Convert to Function Component

Place the caret on a class extending `Component` or `React.Component` with a parameterless
`render()`. The conversion supports:

- Object-literal `state = {…}` or a constructor containing `super(props)` followed by
  `this.state = {…}`. Each literal state key gets its own `useState`.
- Calls to `this.setState({ key: value })` using declared state keys and no callback.
- Arrow-property handlers, which become local constants.
- `componentDidMount` and `componentWillUnmount`, which share one `useEffect` with an empty
  dependency array and a cleanup for the unmount body.
- `static propTypes`, which becomes an assignment after the named component.

The notice names any unsupported class shape or member. Examples include other bases such as
`PureComponent`, an incomplete or ambient declaration, an `implements` clause, decorators,
duplicate or modified members outside the supported signatures, and a constructor with extra
work. Other lifecycle and error-boundary methods, refs, `contextType`, `defaultProps`, ordinary
instance methods and other fields are outside the allow-list.

The conversion also refuses unsupported instance access such as `this` in a non-arrow
callback, `super` outside the constructor call and method `arguments`. State needs distinct
literal keys and reads of individual properties. Direct writes to props, state properties or
handlers, state initializers reading instance members other than props, and static `propTypes`
reading `this` are refused. A setter call needs a nonempty object literal and known keys
without a callback or optional call. An instance member used as a bare JSX tag needs an
uppercase name.

### Convert to Class Component

Place the caret on a synchronous function or arrow component that renders JSX. Its body moves
into `render()`, and its single props binding, including an object destructure, is initialized
from `this.props`. The conversion reuses a suitable React import or imports `Component`.

A call whose name starts with `use` followed by an uppercase letter, such as `useState()` or
`React.useId()`, refuses conversion and names the hook. Async functions, generators, incomplete
declarations, multiple parameters, unsupported or reassigned destructured props bindings and
code that depends on component-scope `this`, `arguments` or `new.target` are also refused.

Run the commands from a writable file in project source. If the source snapshot or syntax is
unavailable, rerun the action from the active editor.

## Web languages

Fogbow highlights CSS (`.css`), SCSS (`.scss`), Less (`.less`), and HTML
(`.html` and `.htm`) when you open a file. Stylesheets highlight selectors,
properties, values, and at-rules, including SCSS and Less variables. HTML
highlights tags, attributes, attribute values, and comments.

The editor's line and block comment commands support SCSS and Less.

## CSS and HTML language servers

Install both servers with one npm command.

```sh
npm i -g vscode-langservers-extracted
```

For a reproducible install, use `npm i -g vscode-langservers-extracted@4.10.0`.
The package provides `vscode-css-language-server` for CSS, SCSS and Less,
and `vscode-html-language-server` for HTML.

In a trusted folder, Fogbow first checks the project's `node_modules/.bin`
for the matching server, then checks the app's PATH. In an untrusted folder,
it uses a PATH executable and Node.js from outside the project. It also
removes project directories from PATH and clears `NODE_OPTIONS` and
`NODE_PATH` before launching the server. Finder and Dock launches have a
shorter PATH. See the [Fogbow.app setup note](getting-started.md#fogbowapp) for
launching with your terminal's PATH.

Syntax highlighting and editing work without a server, including the line
and block comment commands in SCSS and Less. When the CSS server is running,
diagnostics such as unknown properties appear in the editor and Problems.

Click the **CSS** or **HTML** status segment to see the server's state and any
discovery reason. After installing a server, use **Restart Web Language
Servers** to check again. **Web Languages Settings…** opens the status
overview under **Languages → Web Languages**.

### Structure and Go to Definition for stylesheets

The Structure tool window and breadcrumbs use tree-sitter for CSS, SCSS, Less
and HTML, including when a language server offers document symbols. Stylesheet
rows include selectors, nested rules, at-rule blocks, custom properties,
variables, mixins, SCSS functions and placeholders. HTML shows the element
hierarchy with labels such as `main#content.card`. Power Save holds outline
updates from edits until save.

F12 finds stylesheet definitions for classes, custom properties, SCSS
variables, mixins and placeholders, and Less variables and mixins. Class
tokens in HTML `class` and static JSX `className` values also resolve. Fogbow
searches the current file first, then local `@use`, `@import` and `@forward`
targets, then the project. A qualified SCSS reference searches the module
named by its `@use` namespace. Fogbow recognises Sass partials and directory
index files. When a search tier has multiple targets, the chooser lists
their project-relative paths. A stylesheet with no local result can use
the CSS language server. JSX without a stylesheet target falls through to
TypeScript navigation.

F12 builds or refreshes the index on a cancellable utility worker. Open dirty
stylesheets supply their buffer contents. The walk respects `.gitignore` and
skips symlinks, `node_modules` and common build output directories. Sass
`pkg:` imports, remote imports and Less plugins are outside the local index.

### Web completion, hover and formatting

Trigger Completion (⌃Space) opens suggestions from the CSS server in CSS, SCSS
and Less, or from the HTML server in HTML. The editor also opens suggestions
automatically when completion is enabled and the server recognizes the typed
character or prefix. Point at a property, tag or attribute, or use Show Hover
(F1), to read the server's documentation. Power Save pauses automatic
completion and pointer documentation. Both commands remain available.

Reformat Code (⌥⌘L) uses the project's declared Prettier when enabled. When
Prettier is disabled or undeclared, Fogbow uses the primary language server.
Enable `actionsOnSave.reformatWeb` to run the same formatter on ⌘S.

See [Reformat Code](format-and-lint.md#reformat-code).

### Inline colour swatches

The editor shows a small square before supported colour literals in CSS, SCSS
and Less declaration values. It recognizes 3-, 4-, 6- and 8-digit hex,
`rgb()`, `rgba()`, `hsl()`, `hsla()`, CSS colour names and `transparent`.
The functions accept comma or space syntax. HSL hue can be a bare number or
use `deg`, `turn`, `rad` or `grad`. A checkerboard shows through translucent
colours.

In TypeScript and JavaScript a swatch requires a whole string or a static
template literal containing one hex, RGB or HSL colour. A name such as `"red"`,
a string such as `"1px solid #fff"`, and templates with substitutions display
as ordinary text.

Swatches remain available with inlay hints off and in Power Save Mode.
Colour swatches are not shown while Soft Wrap is on. They are also hidden
on lines above the long-line byte limit.

### Colour picker

Click a swatch to open its saturation and value square, hue and opacity
sliders, and literal field. Drag the controls or type a valid colour to update
the literal live. Tab moves focus between controls and the field. Arrow keys
adjust the focused control or move the caret in the field.

Edits keep hex width and case, RGB or HSL syntax, and channel units where the
chosen colour fits. Short hex expands for values that need more digits, and
the notation gains an alpha channel when needed. A named colour keeps its
spelling if the colour stays the same. A different colour uses a CSS name
on an exact match and hex otherwise.
String edits preserve the surrounding quotes.

Press Enter or click outside to keep the changes. Press Escape to restore the
original text. One Undo restores the literal after a committed session.

### Tailwind CSS

Install `@tailwindcss/language-server` in the project and trust the folder.
Fogbow detects a v3 `tailwind.config.*` in the root or beneath a directory
whose `package.json` declares `tailwindcss`. It also detects a v4
`@import "tailwindcss"` within the first 256 KiB of an indexed CSS file.
Changes to these inputs are checked again on resume when Power Save Mode is on.

Tailwind suggestions appear before the primary language server's suggestions
in HTML, CSS-family and JavaScript or TypeScript files, including JSX and TSX.
Colour suggestions include a preview square when the server supplies hex
documentation. Hover shows the generated CSS and Problems lists Tailwind's
own diagnostics, including conflicts between `@apply` utilities.

Open the Web Language Servers status menu to see the Tailwind connection
state and restart the web language servers.

In a trusted Tailwind 3 or later project, a dotted Hint underline marks
unknown classes in static, quoted HTML and JSX attributes. The check waits
for typing to pause and for the server to map the open file to a Tailwind
project. Dynamic expressions and generated class strings are skipped.
Fogbow checks project stylesheets for class definitions before showing
hints. Classes defined only in library or CDN stylesheets can still be flagged.

Power Save Mode pauses these hints. Toggle **Show hints for unknown Tailwind
classes** under **Languages → Web Languages**, or set
`tailwind.lint.unknownClass` to `"off"`.

Fogbow also displays the server's lint rules as configured. The pinned
server supports `cssConflict`, `invalidApply`, `invalidScreen`,
`invalidVariant`, `deprecatedAtRule`, `invalidConfigPath`,
`invalidTailwindDirective`, `invalidSourceDirective`,
`recommendedVariantOrder`, `usedBlocklistedClass` and
`suggestCanonicalClasses`.

### HTML tag assists

In an `.html` or `.htm` file, type `>` to finish an opening tag and insert
its matching close with the caret between the tags. Void elements such as
`br`, `img` and `input`, self-closing tags, and tags that already have a
matching close stay as typed. Type `</` in HTML content to complete the nearest open tag.

Edit either name of a matching tag pair to update its partner live. Both
names are highlighted while the mirror is active. Move the caret out of the
name or press Escape to end the session. One Undo restores both names.
An active snippet keeps its own tab stops. Tab ends a tag mirror and follows
the ordinary editor Tab order.

Marked IME text appears at the caret. Enter commits it to both names and
keeps the mirror active. Escape discards the marked text and ends the mirror.
Tab commits the marked text and ends the mirror. A subsequent Tab follows the
ordinary editor Tab order.

## Code vision

In JavaScript and TypeScript, a line above each declaration shows its project-wide
usage count. Classes and interfaces also show their implementation count when they
have implementations. Fogbow loads counts as the declarations come into view
in the focused editor split.

Code vision runs at the **All** highlighting level and pauses in Power Save Mode.
Set `editor.codeVision.enabled` to `false` in `settings.json` to hide it.

## Frameworks

Fogbow uses locally installed framework servers in trusted projects. The Vue, Angular and Svelte sample projects under `fixtures/` can be opened offline. The [live fixture](../fixtures/frameworks-live/README.md) pins the servers used to verify their protocol contracts.

### Vue and Svelte files

Vue templates and Svelte markup use HTML highlighting. Fogbow highlights Vue mustache delimiters and Svelte expression delimiters and block keywords.

| Block | Supported languages |
|---|---|
| Script or script setup | JavaScript by default, `js`, `jsx`, `ts`, `tsx`. Svelte also accepts `type="text/typescript"`. |
| Style | CSS by default, `css`, `postcss`, `scss`, `less`. |
| Vue template | HTML by default or `lang="html"`. |

Custom blocks, external `src` blocks, unsupported languages such as Pug, Sass and Stylus, and block bodies larger than 1 MiB appear as plain text. JavaScript inside template expressions stays plain. Block highlighting works in untrusted projects and in Power Save Mode.


### Framework language servers

Install the server in your project. Fogbow searches the project’s
`node_modules/.bin` first, then PATH.

- Vue — `npm i -D @vue/language-server @vue/typescript-plugin typescript`
- Angular — `npm i -D @angular/language-server`
- Svelte — `npm i -D svelte-language-server`

Vue, Angular and Svelte servers require a trusted folder because they can load
project configuration and execute plugins. The status segment shows whether the
server is starting, running, missing, blocked by trust or failed. Open its menu
for the reason and install command. **Restart Web Language Servers** restarts
the framework sessions alongside the web sessions. In **Frameworks Settings…**,
each server has an independent Auto/Disabled setting. Disabling a server ends
its session and clears its diagnostics.


### Vue

Vue 3 uses the Vue language server and the TypeScript language server together.
Install matching versions of `@vue/language-server` and
`@vue/typescript-plugin`. A project-local server prefers the project’s plugin.
For a server found on PATH, Fogbow first looks next to that server. The status
menu shows any version mismatch.

Template and style positions use the Vue server. Script positions use the
TypeScript server for completion, hover and Go to Definition. The TypeScript
plugin also supplies type information for Vue template features and publishes
TypeScript diagnostics for the component. Without the plugin, some template
features and script completion and diagnostics are unavailable.

After installing or removing the plugin, restart the TypeScript and web language
servers to apply the change and refresh Vue’s project information. The hybrid
setup is verified with Volar 3.x. Volar 1.x is unsupported.

### Angular

Install the Angular language server in the trusted project with
`npm i -D @angular/language-server`. Fogbow identifies Angular files by the
nearest applicable manifest declaring `@angular/core` or a matching project
framework rule in `.fogbow/frameworks.json`.

In an external HTML template, Angular completion leads the HTML and Tailwind
suggestions, Angular hover is added to the HTML card, and Go to Definition
tries Angular first. In a TypeScript component, Angular handles completion,
hover and definition inside a string or backtick `template` value. TypeScript
handles the surrounding code. Go to Definition can also follow component
`templateUrl` and `styleUrls` references. Angular template diagnostics appear in
Problems.

The Angular server runs a second TypeScript program and increases memory use
in large workspaces. Angular rename, form checks and template intentions are
deferred.

### Svelte

In a trusted Svelte project, install `svelte-language-server` to get completion,
hover, diagnostics, and Go to Definition in `.svelte` documents. Diagnose
errors in the editor or the Problems tool window. Fogbow formats `.svelte`
documents when Prettier or the Svelte language server is available. Svelte
refactors, usages, and debugging are deferred.

### SvelteKit route labels

The Project tree marks route files beneath `src/routes/` if the root
`package.json` declares `@sveltejs/kit`. A root route is `/`. Group folders such
as `(marketing)` drop out of the label, and parameters such as `[slug]` stay in
it. The labels cover `+page.svelte`, `+layout.svelte`, and `+error.svelte` as well
as the JavaScript and TypeScript forms of `+page`, `+page.server`, `+layout`,
`+layout.server`, and `+server`. Fogbow uses the standard routes directory.

### Structure for Vue and Svelte files

Structure and the breadcrumbs use the component's template or markup,
script, and style blocks. Expand a block to see HTML elements, script
declarations, or stylesheet rules. The outline is available in untrusted
folders, and Power Save pauses refreshes after edits.

## Python

Open [the Python sample](../fixtures/python-sample) for a small training
project with Python source, pytest tests and data-format examples. Fogbow
requires folder trust to launch project-local interpreters and tools.

### Highlighting, comments and folding

Fogbow highlights `.py`, `.pyi` and `.pyw` with Tree-sitter. Both comment
commands toggle `#` at the start of the selected lines. Definitions, compound
statements, multiline collections and multiline strings can fold through
their final row. Reindent Lines preserves Python's significant whitespace.

### Interpreters

Click the Python status item or run **Python Interpreter** from the Command
Palette. Fogbow checks a saved choice, `.venv` (including uv and Poetry
environments), `venv`, Poetry, the configured `python.condaEnvironmentPath`
and system `python3`, in that order. The current row is checked. The choice
is stored per project under `python/v1` in Fogbow's application data.

If a uv project has no environment yet, use **Copy** beside `uv sync`.
Broken virtualenv links have a repair command. A project interpreter
requires folder trust, and Power Save pauses the Poetry probe.

### Language server

In a trusted project, Fogbow looks for `basedpyright-langserver` and Ruff
in the selected interpreter's environment first, then in the project's
`.venv/bin` and `venv/bin`, and finally on PATH. Choosing a different
interpreter restarts the server and points it at the new Python executable.

The interpreter status carries the server's state. When basedpyright is
missing, open the menu and use **Copy** beside the installation command.
The server requires a trusted folder. Use
`python.languageServer.enabled` to turn it off. A project without a
Pyright configuration starts in standard type-checking mode. Ruff owns
unused-import and unused-variable diagnostics when enabled, and project
type-checker configuration takes precedence.

Choose **Restart Python Language Servers** from the Python interpreter menu
to restart the basedpyright and Ruff sessions when the command is enabled.

### Go to Definition

With basedpyright running, press **F12** or choose **Go to Definition**
from a Python editor. A single result opens directly. Multiple results
open the definition chooser with project-relative paths and line numbers.
A ready Python server can answer an explicit definition request in Power Save.

### Ruff

Ruff reports lint diagnostics in the editor and Problems. Fogbow looks in
the selected environment before PATH in a trusted project. In an untrusted
project, only an external PATH installation is eligible. Use the interpreter
menu for Ruff's status and install command. The `ruff.enabled` setting
controls the server, and Power Save Mode pauses linting as you type.

### Quick fixes

With Ruff running, press **⌥↵** or choose **Show Context Actions** at a Python
diagnostic. Choose a Ruff quick fix to edit the active file. One **⌘Z** undoes
the fix.

### Run

The Run selector accepts saved Python script and module configurations.
Choose the current interpreter or use uv as the launcher.
[Python configurations](run-scripts.md#python-configurations)

### Indentation

With `editor.autoIndent` enabled, Enter after a Python suite's colon adds one
indentation unit. After a complete `return`, `pass`, `raise`, `break` or
`continue`, Enter removes one indentation unit. Typing the colon for an
over-indented `else`, `elif`, `except` or `finally` aligns the clause with
its preceding header. Quoted punctuation and line comments are ignored.

The rules use the document's indentation settings. `match` and `case` use
ordinary colon indentation, with no automatic clause alignment.

### Structure and breadcrumbs

Open **Structure** to browse Python classes, methods, functions and
module-level variables. Nested definitions appear under their enclosing
symbol. The editor breadcrumbs follow the caret through that hierarchy.
Both use local syntax and work in an untrusted folder. Power Save pauses
outline refreshes while you edit.

## TOML, YAML and Markdown

Tree-sitter highlights TOML (`.toml`), YAML (`.yaml`, `.yml`) and Markdown
(`.md`, `.markdown`). Markdown highlighting uses the block grammar for
headings, markers, fenced code and reference-link destinations.

In TOML and YAML, both comment commands toggle `#` line comments.
In Markdown, **Toggle Block Comment** uses HTML comments. **Toggle Line
Comment** leaves the text alone. [Folding](code-folding.md#toml-yaml-and-markdown)
covers tables, nested YAML blocks, Markdown sections and fences.

### Structure and breadcrumbs

Open **Structure** to browse TOML tables and their keys, YAML documents and
nested keys, or Markdown headings grouped by level. YAML sequence items use
their first scalar mapping pair when one is available. The breadcrumbs
follow the caret through the same hierarchy. Both use local syntax and work
in an untrusted folder. Power Save pauses outline refreshes while you edit.

## Rust

Rust source files (`.rs`) have syntax highlighting. **Toggle Comment**
uses `//` and **Toggle Block Comment** wraps a selection in `/* … */`.

Structure and breadcrumbs show functions, structs, enums, traits,
implementations, inline modules, constants, and methods. Methods appear under
their trait or implementation, and items appear under their inline module.
The outline works without a language server. In Power Save, the outline
refreshes when you save.

Folding covers multiline blocks, item bodies, parameter and argument lists,
grouped imports, macro token trees, and block comments.

In a trusted folder, Fogbow starts one rust-analyzer session for the project
when you open a Rust file. It looks on Run's PATH, then asks rustup for the
project toolchain's rust-analyzer. Install it with
`rustup component add rust-analyzer` when needed. Fogbow ships without the
server. Completion, including auto-imports, hover, and diagnostics work on
open Rust files. Saving a Rust file lets rust-analyzer run its check-on-save.
A rust-analyzer crash can be reported as out of memory by the shared
language-server crash detector.

While a Rust file is active, the status segment shows **Rust** when the
server is ready and adds **starting**, **not installed**, **needs trust**,
or **failed** as appropriate. Open the segment for details. When the
server is missing, **Copy** copies the rustup command shown in the menu,
including the project toolchain if rustup identified it.
Choose **Restart Rust Language Server** from the Rust status menu when the
session is ready and the command is enabled.

Use **Reformat Code** to format with rust-analyzer, or enable
`actionsOnSave.reformatWeb` to format Rust files on ⌘S.
[Formatting and linting](format-and-lint.md#reformat-code)

**Go to Definition** jumps to a Rust symbol's definition. When rust-analyzer
returns several locations, choose a destination from the list.
**Find Usages** groups references by file and shows project-relative paths
for files inside the project.

**Rename Symbol** starts linked editing at a Rust symbol. Multi-file changes
open in Refactor Preview and can be undone together after applying.

Rust inlay hints use rust-analyzer's hint kinds. Use `editor.inlayHints.enabled`
or **Toggle Inlay Hints** to hide or show them. The four hint kind settings
apply to TypeScript and JavaScript. Power Save pauses Rust inlay hints.

**Show Context Actions** previews and applies rust-analyzer's quick fixes
and assists. An assist can start inline rename or show signature help at
the caret after the edit. Power Save pauses automatic checks for Rust
context actions. You can still open them on demand.

Rust project detection starts with `Cargo.toml` in the opened folder and in
its immediate subfolders. Opening a Rust file in a deeper crate adds its nearest
`Cargo.toml` alongside those manifests. If an ancestor declares a Cargo
workspace, Fogbow leaves the crate to that workspace.

Power Save keeps rust-analyzer running and pauses native diagnostics and
check-on-save. Fogbow clears Rust diagnostics. When you leave Power Save,
Fogbow resynchronizes open Rust files and runs one workspace check.

[Rust settings](settings.md#rust) covers the server path, arguments, check-on-save command, and Cargo features.
