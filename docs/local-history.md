# Local history core

`tempest-history` provides synchronous file history for a background executor.
Open a `HistoryStore` with the per-user app-support directory, such as
`~/Library/Application Support/Tempest` on macOS. The caller invokes `record`
with the saved bytes after a successful save. Wiring that call into the editor
save flow is part of the UI milestone. [History API](../crates/tempest-history/src/lib.rs)
· [File saving](file-saving.md)

## Storage and recovery

The store creates `local-history` with mode `0700` because snapshots may contain
private project data. The layout under `<app_support>/local-history/v1/` is

```text
objects/<first two hex digits>/<rest of SHA-256>
files/<SHA-256 of path>.json
last-id
history.lock
```

The path key uses the canonical parent directory and the file name, so the
history remains available after deleting the file while its parent exists.
Identical contents across files share a blob. `record` skips an unchanged
revision and any file over 8 MiB. An unchanged snapshot can still repair a
missing or damaged blob. Revision IDs increase across the store.
`revisions` lists the newest first and `content` verifies the stored hash.
[Store implementation](../crates/tempest-history/src/store.rs)

`atomic::write` syncs the staged file before the rename and syncs the parent
directory after it. Readers return `HistoryError::Corrupt` for an unreadable
index. `record` moves that index to a `.json.corrupt-<ms>` sibling before
creating a fresh index. If any active or quarantined index is unreadable,
`prune` preserves all blobs and returns `HistoryError::Corrupt`. Retention can
still trim readable active indexes. Automatic pruning preserves the blobs and
lets `open` and `record` proceed. [Atomic write](../crates/tempest-project/src/atomic.rs)
· [Retention implementation](../crates/tempest-history/src/retention.rs)

## Retention

The default limits are 7 days and 256 MiB of distinct referenced blobs. Setting
either `Retention` limit to `0` disables that limit. Pruning first drops aged
revisions, then drops the oldest remaining revisions across files to meet the
size limit. It updates the indexes before deleting unreferenced blobs. The
size limit is a soft cap because the newest revision of every path survives,
including paths that were deleted or renamed. Corruption can also postpone
reclaiming disk space. The automatic check runs on `open` and is throttled to
once every 10 minutes per handle on `record`. Call `prune` to run it immediately.

## Restoring and comparing revisions

`restore` saves the current disk bytes as an undo revision when the file exists,
then atomically writes the selected revision. It returns `HistoryError::TooLarge`
if the current file exceeds 8 MiB. Restoring a deleted file recreates it if its
parent directory still exists. Callers must serialize ordinary saves and restores
of the same file. The history lock protects store operations and ordinary saves
write the project file outside that lock.

`diff` compares
any two `Side::Revision` or `Side::Content` values and returns line hunks. A NUL
byte on either side produces `HistoryError::Binary`.
[Diff model](../crates/tempest-diff/src/lib.rs)
