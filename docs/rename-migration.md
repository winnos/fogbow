# Rename and data migration

Fogbow was formerly named Tempest. Quit Tempest before opening Fogbow for the
first time. Changes made by Tempest after the copy stay in the old data.

## What Fogbow copies

| Source | Destination |
| --- | --- |
| `~/Library/Application Support/Tempest/` | `~/Library/Application Support/Fogbow/` |
| `~/Library/Caches/Tempest/` | `~/Library/Caches/Fogbow/` |

Fogbow copies each root independently before opening its stores. It keeps the
old directories and their contents in place. Fogbow uses `.migration.json` to
recognize a completed migration, including when the Fogbow root is a symlink
to the migrated directory. With no Tempest root, Fogbow writes a marker
with `"source": null` so Tempest data appearing later will stay in its old root.

A symlink you create from a Fogbow root to its Tempest counterpart deliberately
shares that data. Writes and deletions through the Fogbow path affect the same
files Tempest uses.

The support copy includes settings, keybindings, trust, recent projects,
plugins, clipboard history, scratch files and local history. Fogbow keeps the
copied history index for each old scratch path and adds an index under each
existing scratch file's new path. For a scratch file deleted before migration,
the copied index remains under the old path.

Turning off clipboard history in Fogbow leaves the Tempest copy in the old
support directory. To remove it, quit Tempest, then delete
`~/Library/Application Support/Tempest/clipboard-history.json`.

On a case-insensitive volume, `Caches/tempest` and `Caches/Tempest` refer to the
same directory. On a case-sensitive volume, Fogbow uses `Caches/tempest` if
`Caches/Tempest` is absent. The default download path for
`scripts/prepare-js-debug.sh` is now `~/Library/Caches/fogbow/`.

Links that resolve inside the Tempest root are redirected to the corresponding
Fogbow path. Links to outside data keep their targets. Fogbow stops migration
if reaching the old root requires going through one of its migration paths.

The macOS bundle ID changed to `io.github.winnos.fogbow`. macOS may ask for
Files and Folders permission again. Allow access if you want Fogbow to open
projects in those folders.

## Check the copy or recover from a failure

A successful copy publishes `.migration.json` inside the corresponding Fogbow
root. It records where the data came from, the file counts and duration, any
unreadable or special entries that were skipped, and any files that kept
changing while Fogbow copied them. On subsequent launches, Fogbow retries
entries it could not open or read and updates the marker. It leaves existing
Fogbow entries in place. The presence of a marker also lets the next launch finish cleaning up
after an interruption immediately following publication. Fogbow syncs files copied without
APFS cloning and all staging directories before publishing the marker, then syncs the
destination parent before and after clearing the pending record.

Fogbow writes `.Fogbow.migration-pending.json` beside the destination before
starting the copy. If the copy fails, Fogbow continues opening, reports the
error to stderr, and retries once other Fogbow sessions have quit. A legacy
root linked to an unavailable volume remains eligible for retry. Free disk
space or restore access to the old directory, then quit and reopen Fogbow.

If a Fogbow root exists without a marker, Fogbow sets it aside as
`Fogbow.before-migration-<unix-seconds>` when importing Tempest data. A numeric
suffix distinguishes names that already exist. Fogbow carries over missing
top-level entries, such as a debugger adapter installed before first launch.
If several attempts set aside data, Fogbow checks the saved directories newest
first and keeps existing entries. A saved symlink to a Fogbow directory also
provides carry-over entries. The marker records the saved directories and the
entries carried over. Quit Fogbow before restoring files from a saved directory.

## Compatibility with the former name

| Existing setting or integration | What Fogbow accepts |
| --- | --- |
| Project configuration | Reads `.tempest/` as a fallback and writes to `.fogbow/`. |
| Plugins | Reads `tempest-plugin.json`, `engines.tempest` and existing `tempest.*` plugin IDs. `fogbow-plugin.json` and `engines.fogbow` take precedence. |
| Clipboard metadata | Reads `tempest_lines` as a fallback and writes `fogbow_lines`. |
| JSON schema URIs | Reads `tempest://schemas/` for settings, keymap, and the bundled VS Code launch, tasks and extensions schemas. The current prefix is `fogbow://schemas/`. |
| Environment overrides | `FOGBOW_JS_DEBUG`, `FOGBOW_LSP_LOG` and `FOGBOW_TSSERVER_MAX_MEMORY_MB` take precedence over `TEMPEST_JS_DEBUG`, `TEMPEST_LSP_LOG` and `TEMPEST_TSSERVER_MAX_MEMORY_MB`, respectively. Empty values are treated as unset. |
| Shell environment and Karma hooks | Exports both `FOGBOW_RESOLVING_ENVIRONMENT` and `TEMPEST_RESOLVING_ENVIRONMENT` during shell discovery, and both `FOGBOW_KARMA_COVERAGE` and `TEMPEST_KARMA_COVERAGE` when coverage is enabled. |
| Integrated terminal | `TERM_PROGRAM` is now `Fogbow`. Update shell checks that use its previous value. |
