# Bookmarks core

`tempest-bookmarks` stores anonymous and mnemonic bookmarks for a whole file
or a zero-based line. Each can carry a description. Mnemonics use `0`–`9` and
`A`–`Z`, with lowercase letters normalized to uppercase. A duplicate target
or a mnemonic already held by another bookmark returns `Conflict` unless the
caller sets `replace`. Reassigning a mnemonic keeps the former bookmark and
clears its mnemonic. The editor UI is a later milestone.
[Public exports](../crates/tempest-bookmarks/src/lib.rs)

## Per-user storage

`BookmarkStore::open` takes the caller's application support directory. With
`~/Library/Application Support/Tempest/` as that directory on macOS, snapshots
live at `~/Library/Application Support/Tempest/bookmarks/v1/<hash>.json`, where
`<hash>` is the SHA-256 digest of the canonical project root. Each snapshot
records the root, project-relative bookmark paths, descriptions and anchor
metadata. It stores hashes of trimmed lines and their immediate neighbours,
with no source text. Writes are atomic. Each persistent mutation reloads the latest snapshot
under the write lock before checking conflicts or assigning IDs. The core has no network access and
requires no folder trust. [Storage implementation](../crates/tempest-bookmarks/src/store.rs)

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
[Anchor matching](../crates/tempest-bookmarks/src/anchor.rs)
