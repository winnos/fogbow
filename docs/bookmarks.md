# Bookmarks core

`fogbow-bookmarks` stores anonymous and mnemonic bookmarks for a whole file
or a zero-based line. Each can carry a description. Mnemonics use `0`–`9` and
`A`–`Z`, with lowercase letters normalized to uppercase. A duplicate target
or a mnemonic already held by another bookmark returns `Conflict` unless the
caller sets `replace`. Reassigning a mnemonic keeps the former bookmark and
clears its mnemonic.
[Public exports](../crates/fogbow-bookmarks/src/lib.rs)

## In the editor

Press F3 or choose **Toggle Bookmark** from the editor context menu to add or remove
a bookmark on the caret's line. Bookmarks follow edits and stay attached when you
rename or move a project file or folder. Moving a file to Trash keeps its bookmarks
so the marks are available when you restore the file.

## Per-user storage

`BookmarkStore::open` takes the caller's application support directory. With
`~/Library/Application Support/Fogbow/` as that directory on macOS, snapshots
live at `~/Library/Application Support/Fogbow/bookmarks/v2/<hash>.json`, where
`<hash>` is the SHA-256 digest of the canonical project root. Each snapshot
records the root, lists and branch sets, with project-relative bookmark paths,
descriptions and anchor metadata. It stores hashes of trimmed lines and their immediate neighbours,
with no source text. Writes are atomic. Each persistent mutation reloads the latest snapshot
under the write lock before checking conflicts or assigning IDs. The core has no network access and
requires no folder trust. [Storage implementation](../crates/fogbow-bookmarks/src/store.rs)

## Migration

When the v2 snapshot is missing, the store imports matching
`bookmarks/v1/<hash>.json` data into the base set's `Bookmarks` list. The
migration preserves bookmark IDs, descriptions, mnemonics and saved anchors.
An invalid v2 snapshot is quarantined in its own directory, then the store
tries the same migration. Open and subsequent writes use the same recovery
path. The new build leaves the v1 snapshot byte-identical, including when it
cannot parse it. If there is no usable v1 snapshot, the store starts empty.

### Older builds and rollback

Once v2 exists, edits in older builds update only v1 and edits in newer builds
update only v2. To import the current v1 data again, delete the project's
`bookmarks/v2/<hash>.json`. This discards any lists, branch sets or changes
stored only in v2. The next open or persistent mutation re-imports v1. To roll
back the code, use the older build and drop the feature branch. Older builds
can still read v1.

## Lists and breakpoints

List names, order and contents are independent in each set. Each set starts
with a `Bookmarks` list. Use `lists` for display order and
`in_list` for the bookmarks in a list. The `default_list` receives new
bookmarks. Use `create_list`, `rename_list` and `set_default_list` to manage
lists. Names are trimmed and must be unique within a set. A list keeps its
`ListId` when renamed. `delete_list` deletes the list and its bookmarks.
Deleting the default or only list returns `DefaultList`. Choose another
default before deleting the current one.

Use `move_to_list` for a move between lists or a drop within the same list.
Its optional zero-based index is counted after removal from the original
position. Omit the index or pass one past the end to append. `move_up` and
`move_down` move one position within the current list. A move that leaves the
position unchanged skips the write. `grouped` orders files by their first
appearance and preserves bookmark order within each file.

Call `views` with the current slice of caller-provided `Breakpoint` values.
The DAP layer converts its one-based lines to zero-based lines before this
call. `ListView` returns the bookmark lists followed by one read-only
breakpoints view, even when there are no breakpoints. It groups breakpoints
by file, accepts absolute and project-relative paths, and drops paths
outside the project. Breakpoints have no `BookmarkId` and are never persisted.

## Branch sets

Following named branches is enabled by default. Until the first named branch
report, the store uses the base set. `active_branch` reports which set is
active. Use `follow_branches` to read the setting and `set_follow_branches`
to change it. The setting and active set survive reopen. The store retains every
saved branch set indefinitely, including sets for deleted branches. Each save
rewrites every saved set, so projects with hundreds of branches can see larger
snapshots and slower saves.

| Reported HEAD | Result |
| --- | --- |
| First visit to a named branch | `Forked`. Copies the active lists, default and saved bookmarks. List IDs stay the same and bookmarks receive fresh IDs. |
| Return to a previously visited branch | `Restored`. Selects its saved set with its existing IDs. |
| Active branch reported again | `Unchanged`. |
| Detached HEAD | `Unchanged`. The active set stays selected. |
| Named branch before its first commit | Uses the same rules as any named branch. Its first commit keeps the same set. |
| Branch following disabled | `Unchanged`. The current set stays selected until following is enabled and a new head is reported. |

The caller obtains a fresh `Head` from repository status through
`fogbow-git` and passes it to `follow_head` immediately after opening the
store, before handing out any bookmark IDs. Use freshly read heads for later
updates too. On a `Switch` of `Restored` or `Forked`, reconcile every open
document with `reconcile(path, text)` and refresh the displayed bookmarks.
If an edit returns `BookmarkError::ActiveSetChanged`, re-read the store's
active state, reconcile every open document and let the user retry.
Switching drops unsaved live positions. The bookmark store itself requires no
folder trust. Branch following is inactive in untrusted folders because
`fogbow-git` cannot supply a `Head`.

## Line anchoring

For an open document, `apply_edits` moves in-memory anchors through edits.
Deleting an anchored row can leave its bookmark at the edit's start as
`Approximate`, including a deletion that starts on the preceding line. On save or close, `sync` takes the current text, refreshes the
line and neighbour hashes, marks the anchors `Exact` and persists them.

On open or reload, `reconcile` checks the stored line and the recorded
neighbours. If that context differs, it searches 200 lines to either side
before falling back to the whole file. Among matches in each search, it
prefers more matching neighbours, then the closest row, then the earlier row.
If the line hash is missing, the bookmark keeps its stored position, clamped
to the last line, and is marked `Approximate`.
[Anchor matching](../crates/fogbow-bookmarks/src/anchor.rs)

## In the editor

Line bookmarks appear in the gutter just after the fold chevrons. Hover over a
bookmark with a description to read it. Press F3 or choose **Toggle Bookmark**
from the editor context menu to add or remove the bookmark on the caret line.

## Bookmarks tool window

The desktop window shows line and file bookmarks with mnemonics and
descriptions. Named-list management, per-branch sets and the breakpoint view
are library APIs.

Press ⌘2 or choose **View → Tool Windows → Bookmarks**. The left dock groups
bookmarks by project-relative path. Use ↑ and ↓ to select a row, and ← and →
to collapse or expand a group. Press Enter to open a bookmark or toggle a file
group. Press Delete to remove the selected bookmark, or F2 or ⇧F6 to edit
its description. Escape returns focus to the editor.

Select a file in the Project tree and press F3 or choose **Toggle Bookmark**
from its context menu to add or remove a whole-file bookmark. Press ⌥F3 on a
selected file to pick a mnemonic for it. Line bookmarks without a description
show the trimmed source line.

A bookmark whose file was moved to Trash stays in the list and shows
**file not found**. Trying to jump to it shows a status message. Restore the
file to use the bookmark again, or select the bookmark and press Delete.
