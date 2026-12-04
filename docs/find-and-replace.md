# Find and replace

Press ⌘F to find in the active document, or ⌥⌘F to show the replace row.
The find field takes focus and selects its query. A single-line document
selection seeds the query; otherwise the word under the caret seeds it.
Regex metacharacters in a seed are escaped when regular expressions are on.
Typing a query highlights matches without changing the document selection.
Queries, replacement text and options survive closing the bar for the session.

On a read-only document, ⌥⌘F opens the find bar without the replace row.
The wanted replace row returns when a writable document becomes active.
If the row hides while its field has focus, focus moves to the find field.

## Commands and keys

These are the default action bindings; see [key bindings](settings.md#keymap)
to change them. Tooltips show the effective bindings.

| Action identifier | Default | Effect |
|---|---|---|
| `Find` | `cmd-f` (⌘F) | Open find and focus its field |
| `Replace` | `alt-cmd-f` (⌥⌘F) | Open find with the replace row wanted |
| `FindNext` | `cmd-g` (⌘G) | Select the next match, wrapping at the end |
| `FindPrevious` | `shift-cmd-g` (⇧⌘G) | Select the previous match, wrapping at the start |
| `ToggleFindCaseSensitive` | `alt-cmd-c` (⌥⌘C) | Match Case |
| `ToggleFindWholeWord` | `alt-cmd-w` (⌥⌘W) | Match Whole Word |
| `ToggleFindRegex` | `alt-cmd-r` (⌥⌘R) | Use Regular Expression |
| `ToggleFindInSelection` | `alt-cmd-l` (⌥⌘L) | Find in Selection |
| `SelectAllMatches` | `alt-enter` (⌥⏎) | Turn matches into selections, close the bar and focus the editor |
| `ReplaceOne` | Unbound | Replace the current match and select the next one |
| `ReplaceAll` | `alt-cmd-enter` (⌥⌘⏎) in the Find and Replace fields | Replace every match in one transaction |
| `SelectAllOccurrences` | `shift-cmd-l` (⇧⌘L) | With the editor focused, select occurrences of the word under the caret |

⇧⌘L keeps its occurrence-selection meaning while the bar is open.
Select All Matches keeps the current match primary and stops at 1,000
selections with `Stopped at 1000 selections`.

In `keymap.json`, assign `ReplaceAll` a new key to move its shortcut, or bind
`alt-cmd-enter` to `null` to remove the default. The Replace All button shows
the effective shortcut.

While a bar field has focus, these editing keys are fixed:

| Key | Effect |
|---|---|
| Enter | Next match in Find; replace the current match and select the next in Replace |
| Shift-Enter | Previous match |
| Tab / Shift-Tab | Move between the two fields, committing the composition being left; with one field, consume the key |
| Escape | Close the bar and focus the editor; after typing or navigation, select the current match |

Enter during a composition commits it without navigating or replacing.
Typing, marked text, Backspace, clipboard commands, Select All and Undo/Redo
act on the focused field. Both fields are single-line inputs; pasted line
breaks become spaces. With the editor focused, Escape first handles a
composition or collapses multiple selections; a later unhandled Escape closes
the bar without changing selections. Find jumps add no
Back/Forward history entries. ⌘G can use the last query with the bar closed.

## Options and patterns

Match Case distinguishes upper- and lowercase text. With it off, matching
ignores case. Match Whole Word excludes a match joined to a neighbouring
word character (a letter, number or underscore); combining marks stay with
their grapheme. Use Regular Expression treats the query as a pattern.
Find in Selection captures the document's nonempty selections and keeps only
matches entirely inside them. It is disabled without a document selection.
The scope follows edits and stays after navigation collapses the selection;
closing the bar or switching tabs clears it.

Patterns use the Unicode syntax of
[`regex` 1.13.1](https://docs.rs/regex/1.13.1/regex/#syntax): character classes
such as `[a-z]` and `\d`, repetition such as `*`, `+` and `{2,4}`, alternatives
with `|`, groups with parentheses, and named groups such as `(?P<word>...)`.
There is **no look-around and no backreferences** in patterns. `^` and `$`
are line anchors, and `.` does not match a line break. Write `\n` for a line
break; `\r\n` in a pattern also means a line break. An invalid pattern shows
its message and clears highlights until corrected.

Matching is exact on accents and Unicode normalisation form: `e` does not
match `ế`, and NFC text does not match its NFD spelling. The case toggle
changes only case matching. Match and replacement edges respect grapheme
boundaries.

## Replacement text

With regular expressions off, replacement text is literal, including dollars
and backslashes. With regular expressions on, the following templates apply.
Examples show replacement-field text directly, without JSON or Rust escaping.

| Template | Meaning and example |
|---|---|
| `$0` | Whole match: pattern `cat`, replacement `[$0]` produces `[cat]` |
| `$1`…`$99` | Numbered group: `(a)(bc)` with `$2$1` produces `bca` |
| `${name}` | Named group: `(?P<word>cat)` with `${word}s` produces `cats` |
| `${12}` | Braced group number; for example `(cat)` with `${1}s` produces `cats` |
| `$$` | Dollar sign: `cat` with `$$` produces `$` |
| `\n` | Line break: `cat` with `a\nb` produces `a`, a line break, then `b` |
| `\r\n` | Also one line break: `a\r\nb` produces the same text as `a\nb` |
| `\t` | Tab: `a\tb` produces `a`, a tab, then `b` |
| `\\` | Backslash: `cat` with `\\` produces one `\` |
| `\$` | Dollar sign: `cat` with `\$` produces `$` |
| `\u` | Uppercase the next character: `cat` with `\u$0` produces `Cat` |
| `\l` | Lowercase the next character: `CAT` with `\l$0` produces `cAT` |
| `\U…\E` | Uppercase a run: `tiếng` with `\U$0\E` produces `TIẾNG` |
| `\L…\E` | Lowercase a run: `TIẾNG` with `\L$0\E` produces `tiếng` |

A two-digit reference uses both digits when that group exists; otherwise it
uses the first digit as the group and leaves the second literal. For example,
with `(cat)` and no group 12, `$12` produces `cat2`. Braced numbers name the
exact group. A group that did not participate expands to empty text: `(a)?b`
matching `b` with `$1` deletes that match. A backslash before another character
is kept: `\q` produces `\q`. Case conversion is Unicode-aware; a run without
`\E` continues to the end, so `\U$0` also changes `tiếng` to `TIẾNG`.

An unknown group or an unterminated `${` shows an error and disables
replacement. Find remains usable. If the pattern is also invalid, its message
takes precedence. An empty replacement deletes the match. Replace One expands
the current match, then moves to the first match at or after the inserted
text's end, wrapping when needed; a replacement containing the query is skipped
on that forward pass. Each replacement command is one undo step.

CRLF files are searched as LF text internally, and saving preserves their
CRLF endings, including line breaks inserted by replacement. A lone carriage
return remains text; `\r` in a pattern matches it. See
[file saving and line-ending policy](file-saving.md).

## Limits

Only the first 20,000 matches are stored and highlighted. Above that limit,
the counter shows `20000+` (or an index such as `3 of 20000+`). Find Next
still reaches matches beyond the list, and the current match stays highlighted.

Replace All searches beyond the highlight limit and honours the selection
scope. It maps all existing carets through the edits and applies one transaction,
so one Undo restores both text and carets. With no matches it adds no undo step.
Above 100,000 matches it changes nothing and shows
`Too many matches to replace (100000+)` until the query, options, scope or
document changes. Narrow the search before trying again.

## Find in Files

Press ⌘⇧F or choose **Edit → Find → Find in Files** to search from the Find dock. The query starts with the single-line editor selection or the word at the caret when available. Match Case, Words, and Regex apply the same rules as editor Find. Queries update after a short pause while you type. Enter starts the search immediately and focuses the results. Down moves to the tree.

Enter comma-separated file masks such as `*.ts,!*.spec.ts`. A leading `!` excludes a pattern. Braces can contain alternatives such as `*.{ts,tsx}`. Click **Project** to open the scope picker. Choose a scope or pick **Directory…** and enter a project-relative directory. File masks apply alongside your selection. The search still applies the project's ignore rules, and it includes unsaved text in open buffers. Search reports when it reaches the 20,000-match cap or skips files. [Named scopes](scopes.md#where-to-choose-a-scope)

## The Find tool window

Press ⌘3 to show or hide the Find tool window. Results stream into a tree grouped by file. Use ↑ and ↓ to move between rows. Enter, F4, and a double-click on a match select it in the editor. Escape returns keyboard focus to the editor.

Find in Files raises a short dock toward its default height within the available window space. The status row disappears first as the dock gets shorter, leaving the query, file masks, directory scope, and room for results. At the 120 px clamped height, the header and at least one results row fit. The rest of the panel clips when the window is too small to display it.

| Key in the results tree | Action |
|---|---|
| → / ← | Expand, collapse, or move between a file and its matches. |
| ⌘= / ⌘- | Expand or collapse all files. |
| ⌘⌥↓ / ⌘⌥↑ | Move to the next or previous match and expand its file. |
| Page Down / Page Up | Move by a visible page. |
| Home / End | Move to the first or last row. |
| Backspace / Delete | Exclude or restore the selected match or file. Excluded rows are struck through. |

Next Occurrence and Previous Occurrence are also available in the command palette. From the editor they open the selected match directly.

Each search has a tab. A new search replaces the active unpinned tab or the most recent unpinned tab. If all tabs are pinned, it opens another tab. Use **Pin** in the toolbar or the tab’s context menu to keep a search. A pinned tab’s search fields are read-only. Each tab keeps its result selection and scroll position.

Use **Rerun** or ⌘R in the Find dock to refresh the active tab. Exclusions follow matching lines when files change. The status reports exclusions that could no longer be matched. Use **Close** or ⌘W to close a search tab. Closing the last tab leaves the Find dock open on **No searches yet**.

Select a match to see ten lines of source on either side of it in the read-only preview. The current match has an outline, and nearby matches in the file are highlighted. The preview includes unsaved text from open files. If the result is out of date, rerun the search. Press Tab from the tree to focus the preview, use the arrow or page keys to scroll, and press Enter to open the match in the editor. Find gives the tree the full width when the preview would be too narrow.

## Replace in Project

Press ⌘⇧R to open Replace in Files. Enter the search query and press Tab to
enter the replacement. The tree previews each included change as old → new,
and the source pane shows the selected change in context. An empty replacement
previews a deletion. Press ⌘⇧F to return to Find in Files.

In Regex mode, [replacement text](#replacement-text) supports numbered and
named groups and case operators. Use a mask such as `*.ts,!*.spec.ts` to include
TypeScript files and skip test files. The scope picker also limits the
replacement preview. Select a match or file row and press Backspace or Delete
to toggle its exclusion. [Named scopes](scopes.md#where-to-choose-a-scope)

Select an occurrence or file row and choose **Replace** to apply the included
matches in that selection. **Replace All** applies all included preview matches.
When results are capped, you can replace individual occurrences. Narrow the
search to replace a file, group, or all matches.
Open files stay unsaved, including files with existing unsaved edits. One Undo
in each affected editor tab reverts that file's replacements. **Save All** is
available afterward.

If any affected files are closed, the Find window asks for confirmation in the
replacement row. The warning gives the number of closed files whose changes
cannot be undone in Tempest. Each closed file receives one atomic write after
Tempest records its previous bytes in [local history](local-history.md). Files
above the history store's 8 MiB limit, or whose revision could not be recorded,
are skipped. The outcome also reports read-only files and files that changed
since the preview. Rerun the search to refresh stale matches.

## Find Usages

Press ⌥F7 on a symbol, or choose **Find Usages** in Edit › Find or the editor's
context menu. The language server must support references. The tab searches
**All places**, including dependency and external references returned by the
server. Choose a named scope in the Find header to filter the same answer.
The request excludes the declaration. [Named scopes](scopes.md#where-to-choose-a-scope)

Results are grouped by **Read**, **Write**, and **Import**, then by file. The
kinds come from syntax. An assignment through an alias can appear as a read
of the original symbol. Files without a supported grammar appear under Read
with a plain **usage** label. Select a usage to preview it, then press Enter
or F4 to open it in the editor.

Press ⌘R in Find to rerun from the original symbol. The tab follows edits
above the symbol. If the symbol changed or its file closed, press ⌥F7 again
at its current location. Requests time out after 10 seconds. Find reports
when the server returns more than the 20,000 usage limit.

The Find tree and usages popup mark a row stale when its source range cannot
be checked or no longer matches the symbol. Rerun the search to locate it again.

Press ⌘⌥F7 for **Show Usages** at the caret. Each row shows the source line,
file path and line number, with a badge when the usage kind is known. Use
↑, ↓, Page Up and Page Down to move. Enter opens the selected usage and
Escape returns focus to the editor. The popup adds 100 rows at a time.
Select **Show N more** and press Enter to load the next page.

Show Usages starts with **Project Files**. Press ⌘⌥F7 again to switch
between the popup session's last non-All places scope and **All places**,
which includes dependency and external references returned by the server.
The scope filters the same answer. **Analysing…** appears while the language
server starts or reports work in progress before results arrive. The popup
flags answers delivered during that progress because they may be incomplete.

Press ⌥F7 or click **Open in Find Window** to move the current scope's
full result set to a Find tab, including rows beyond the current popup page.
The Find window applies its usual pin and tab reuse rules.

## Search Everywhere

Tap Shift twice or choose **Search Everywhere…** in Navigate or the command
palette. **All**
starts with recent files. After you type a query, it shows up to five results
per source in tab order. Select **More** to open that source's tab with the
same query.

- **Classes** shows classes, interfaces, enums and structs from the workspace
  symbol results. **Symbols** shows all kinds. Both tabs use the same language
  server request. The server's first 500 symbols are available to filter.
- **Files** matches file names and paths using the quick-open index.
- **Actions** matches command palette entries and runs them in the context you
  opened the popup from.
- **Text** searches project files for literal text without regard to case. It
  includes unsaved edits to open files and shows up to 200 matches. All adds
  Text results once the query reaches three characters.

Use Tab and Shift+Tab to cycle tabs, the arrow and page keys to move through
results, Enter to open or run the selection, and Escape to close. While
composing text, Enter and Tab commit the mark in place and Escape clears it.
