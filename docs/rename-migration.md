# Rename and data migration

Fogbow was formerly named Tempest. Quit Tempest before opening Fogbow for the
first time. Changes made by Tempest after the copy stay in the old data.

## What Fogbow copies

| Source | Destination |
| --- | --- |
| `~/Library/Application Support/Tempest/` | `~/Library/Application Support/Fogbow/` |
| `~/Library/Caches/Tempest/` | `~/Library/Caches/Fogbow/` |

Fogbow copies each root independently before opening its stores. It keeps the
old directories and their contents in place. An existing Fogbow root is kept
as-is, except when a pending record identifies an interrupted migration.

The support copy includes settings, keybindings, trust, recent projects,
plugins, clipboard history, scratch files and local history. Fogbow keeps the
copied history index for each old scratch path and adds an index under each
existing scratch file's new path. For a scratch file deleted before migration,
the copied index remains under the old path.

On a case-insensitive volume, `Caches/tempest` and `Caches/Tempest` refer to the
same directory. The default download path for `scripts/prepare-js-debug.sh`
is now `~/Library/Caches/fogbow/`. On a case-sensitive volume, a separate
lowercase cache stays at its original path.

The macOS bundle ID changed to `io.github.winnos.fogbow`. macOS may ask for
Files and Folders permission again. Allow access if you want Fogbow to open
projects in those folders.

## Check the copy or recover from a failure

A successful copy publishes `.migration.json` inside the corresponding Fogbow
root. It records where the data came from, the file counts and duration, any
unreadable or special entries that were skipped, and any files that kept
changing while Fogbow copied them. Check the old root for items named in the
marker. The presence of a marker also lets the next launch finish cleaning up
after an interruption immediately following publication.

Fogbow writes `.Fogbow.migration-pending.json` beside the destination before
starting the copy. If the copy fails, Fogbow continues opening, reports the
error to stderr, and retries on the next normal launch. Free disk space or
restore access to the old directory, then quit and reopen Fogbow.

If a session wrote data to the new root after a failed copy, a successful
retry keeps that entire root beside the new copy as
`Fogbow.after-failed-migration-<unix-seconds>`. A numeric suffix distinguishes
names that already exist. The marker names the saved directory. Quit Fogbow
before restoring individual files from it, and compare them with the migrated
versions before replacing anything.

To keep an existing Fogbow root and stop retrying its migration, quit Fogbow
and remove the corresponding `.Fogbow.migration-pending.json` from
`~/Library/Application Support/` or `~/Library/Caches/`. If the Fogbow root is
still absent and the old root is available, the next launch will start a
first-time copy.

## Compatibility with the former name

| Existing setting or integration | What Fogbow accepts |
| --- | --- |
| Project configuration | Reads `.tempest/` as a fallback and writes to `.fogbow/`. |
| Plugins | Reads `tempest-plugin.json`, `engines.tempest` and existing `tempest.*` plugin IDs. New plugins use `fogbow-plugin.json` and `engines.fogbow`. |
| Clipboard metadata | Reads `tempest_lines` and writes `fogbow_lines`. |
| JSON schema URIs | Reads `tempest://schemas/` for settings, keymap, and the bundled VS Code launch, tasks and extensions schemas. The current prefix is `fogbow://schemas/`. |
| Environment overrides | `FOGBOW_JS_DEBUG`, `FOGBOW_LSP_LOG` and `FOGBOW_TSSERVER_MAX_MEMORY_MB` take precedence over `TEMPEST_JS_DEBUG`, `TEMPEST_LSP_LOG` and `TEMPEST_TSSERVER_MAX_MEMORY_MB`, respectively. Empty values are treated as unset. |
| Shell environment and Karma hooks | Exports both `FOGBOW_RESOLVING_ENVIRONMENT` and `TEMPEST_RESOLVING_ENVIRONMENT` during shell discovery, and both `FOGBOW_KARMA_COVERAGE` and `TEMPEST_KARMA_COVERAGE` when coverage is enabled. |
| Integrated terminal | `TERM_PROGRAM` is now `Fogbow`. Update shell checks that use its previous value. |
