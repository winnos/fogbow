# Code folding

Folding hides rows under a syntax header. Use the command palette or the
default macOS shortcuts to fold and unfold code.

<!-- fold-actions -->
| Action ID | Action | Default key | Keymap binding |
| --- | --- | --- | --- |
| `Fold` | Fold | ⌥⌘[ | `alt-cmd-[` |
| `Unfold` | Unfold | ⌥⌘] | `alt-cmd-]` |
| `FoldAll` | Fold All | ⇧⌥⌘[ | `alt-cmd-{` |
| `UnfoldAll` | Unfold All | ⇧⌥⌘] | `alt-cmd-}` |
<!-- /fold-actions -->

The shortcuts are shown for the US layout. See [settings and key bindings](settings.md)
for customization. Fold tries the caret's header row first, then its group of
consecutive imports, then the innermost foldable block under the caret.
Unfold opens the fold at a caret's header. Fold All includes nested blocks
and chooses the outermost candidate when several share a header row.
Opening an outer fold leaves any nested folds in place.

Folded headers always show a right chevron. Hover over the editor to see down
chevrons on rows that can fold. Click a chevron's gutter slot anywhere along
the height of its row to toggle the fold. Clicking the placeholder also
unfolds the block and keeps the caret in place.

## Which rows are hidden

The header stays visible. A fold hides the whole rows between the header and
the end of the block. It also hides the last row if the syntax's actual
closing token ends that row, apart from whitespace. In that case the
placeholder shows the token. A last row such as `foo(); }` disappears and the
placeholder shows `⋯}`. A row such as `} else {` stays visible. When the
parser finds no closing token, the final row stays visible. Groups of
consecutive imports hide all rows after the first import's header.

## Editing and revealing text

- An edit before a fold shifts it with the text. An edit inside a fold keeps
  it provisionally. The next fresh parse must still identify a fold on the
  same header with the same adjusted end, or the fold opens.
- Editing the header boundary, the closing token or the final hidden line
  break opens the fold. Inserting exactly at the header end also opens it.
- Folding changes only the view and adds no undo entry. Undo and redo act on
  text and follow the same edit rules. They never restore a removed fold.
- Folding moves any caret it would hide to the visible header end. Movement
  or navigation into hidden text opens the enclosing folds. Find also opens
  folds that hide part of the current match. A selection can span hidden
  rows and still copy, cut or replace their text.
- Marked text at the header end pushes the placeholder to the right during
  composition. Cancelling keeps the fold. Committing at the header end
  opens it.

| Command | Behaviour around a fold |
| --- | --- |
| Up/Down, Add Caret Above/Below, Add Carets to Line Ends | Use visible rows. |
| Move Line Up/Down, Duplicate Line, Delete Line, whole-line Copy/Cut | Treat the header and hidden rows as one unit. Move Line also treats a folded neighbour as one unit. |
| Left/Right, word, semantic and bracket navigation, Go to Block Start/End | Use buffer positions and reveal a hidden destination. |
| Line Start/End, Home/End | Use the caret's visible buffer row. |
| New Line Above | Inserts above the header and shifts the fold. |
| New Line Below | Inserts at the header end, opens the fold and puts the new line directly under the header. |
| Linewise paste | Uses the caret's buffer row. |
| Copy Reference, Go to Line, language-server positions, diagnostics, Problems | Use file line numbers. Go to Line reveals the destination. |
| Toggle Comment, Reindent Lines, Indent, Outdent | Act per covered buffer row. |

## Custom regions

Name a region on its opening comment and close it with a matching end
comment. For example, use `//#region Helpers` and `//#endregion`, or
`// <editor-fold desc="Helpers">` and `// </editor-fold>`.
`// #region` / `// #endregion` and `//region` / `//endregion` also work.
Use the equivalent single-line block comments in languages that support
them, such as `/* #region Helpers */` and `/* #endregion */`.

Regions can nest. The first recognized opening marker chooses the style
for the whole file. Unmatched markers are ignored. The opening line
stays visible with its name and a `⋯` placeholder, and the end marker
folds with the body. Use the gutter chevron or the existing Fold, Unfold,
Fold All and Unfold All commands.

## Availability and limits

Folds stay with an open tab, including after a rename or move. A language
change revalidates every fold against the new grammar, or opens them all if
the new language has no grammar. Reloading the file, closing the tab or
restarting Tempest discards its folds. Read-only tabs support folding.

Syntax folding is available for TypeScript, TSX, JavaScript/JSX and JSON.
Rust folds multiline blocks, item bodies, parameter and argument lists,
grouped imports, macro token trees, and block comments.
Large-file mode (files over 20,000,000 bytes at open) and files without a
folding grammar show every row. Folding uses syntax trees and works on whole
rows. Indentation folding, language-server folding ranges, inline folding,
folding a selection, recursive fold commands, unfolding to a level, a
fold-doc-comments command, and hover previews of hidden text are outside
this feature. Controls are in the palette, keymap and gutter. There is no
folding menu or fold-on-open setting.

## Python

Python's folding grammar covers classes, functions, compound statements,
multiline collections and multiline strings. A decorated definition keeps
the `def` or `class` header visible. The body folds through its last line.

## TOML, YAML and Markdown

TOML folds tables and array tables. YAML folds multiline mapping pairs and
sequence items. Markdown folds sections and fenced code blocks. The header
or opening marker stays visible and the fold hides through the last row.
