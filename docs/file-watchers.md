# File watchers

`tempest-watchers` runs configured tools through `tempest-process` when files
change. Rules live in the project at `.tempest/watchers.json`. Folder trust is
required to read the rules or start the watcher. The engine reloads trust
before each config read and again immediately before each spawn. Revocation
produces a `Refused` event and leaves the rule eligible for future runs.
The watcher has no registry or other network client of its own. A launched
tool runs as a normal process and can use the network.
[Public exports](../crates/tempest-watchers/src/lib.rs) · [Process runner](process-and-pty.md)

## Configuration

The file uses JSONC and holds a `watchers` array. A missing file means an
empty rule list. This rule calls a project tool with each changed TypeScript
file as one argument.

```jsonc
{
  "watchers": [
    {
      "name": "check-ts",
      "files": ["src/**/*.ts"],
      "exclude": ["src/generated/**"],
      "program": "tools/check-ts",
      "args": ["$FilePath$"],
      "cwd": "$ProjectRoot$",
      "debounce_ms": 300,
      "output_filter": "$FILE_PATH$:$LINE$:$COLUMN$: $MESSAGE$"
    }
  ]
}
```

`name`, `files` and `program` are required, and names must be unique.
`enabled` defaults to `true`, `exclude` and `args` to empty arrays, `cwd` to
`$ProjectRoot$`, `debounce_ms` to 300, and `output_filter` is optional. Globs
match project-relative paths with `/` as a separator. A file must match a
`files` glob and no `exclude` glob. Deletions do not trigger runs.
[Rule loader](../crates/tempest-watchers/src/config.rs)

`args` and `cwd` can use `$ProjectRoot$` for the absolute project root,
`$FilePath$` for the absolute changed path, `$FileDir$` for its directory,
`$FileName$` for its basename and `$FileNameWithoutExtension$` for its stem.
Each `args` entry is passed directly as one argument. Relative `cwd` values
are resolved from the project root. A program name containing `/` is joined
to the root, and other names are looked up on the supplied `PATH`.
[Macro expansion](../crates/tempest-watchers/src/macros.rs)

## In the app

Tempest starts one watcher engine for the open trusted folder when it finds
rules. The Project tree forwards disk changes. Saving a document sends an
immediate change, and the matching filesystem notification is coalesced
with that save. A filesystem rescan reloads the rules. Missed saves remain
unreplayed after a rescan.

Set `auto_save` to `true` to save a matching, dirty document after its
debounce period, once the editor is clear of text composition and dialogs.
This option defaults to `false`. The rule's normal debounce then applies to
the resulting filesystem change.

`output_paths` is an optional array of paths using the same macros as
`args`. Relative paths resolve from the project root. When a tool exits,
Tempest refreshes the listed project outputs and reloads matching clean
tabs from disk.

Each rule has a Run console with its input path, tool output and exit status.
A failure opens and focuses its tab. Configure the watcher in
`.tempest/watchers.json` and save a matching file to trigger it again.
Power Save holds new launches and auto-saves while running tools finish.
Switching folders or quitting Tempest stops and reaps the active tools.

## Debounce and coalescing

The built-in project watcher applies the project's ignore rules. During the
first debounce window after registration, it filters file write notifications
whose current modification time predates watcher startup. The project watcher
delivers a batch after 200 ms without new changes or, while changes keep arriving,
no later than 1 s after the batch's first change. Each rule
then waits for its own quiet period after the last matching change. A batch
runs once per changed file when `args` or `cwd` use a file macro, or once for
the batch otherwise. Runs for a rule are sequential. Changes during an
initial run are collected for one follow-up batch after exit. The follow-up
also records changes that arrive during its runs and schedules no further
batch for those changes.

When ignore rules change, the project watcher sends a rescan followed by any
collected file changes that still pass the refreshed ignore rules.
Directory moves also trigger a rescan. Files arriving under the new path
are reported as changes if the project ignore rules include them.

At the end of a run, the engine records the size, modification time and
SHA-256 content hash of each triggering path and matching path changed during
the run, when those fingerprints can be read. A later event with the same
fingerprint is ignored by that rule. A changed fingerprint can trigger it
again. A user save just before the tool exits can be captured in the exit
fingerprint and suppressed. [Watcher engine](../crates/tempest-watchers/src/engine.rs)

## Output and rule state

The output filter turns complete stdout and stderr lines into problems. It
skips lines longer than 64 KiB while raw output remains available. The filter
compiles to a full-line regex with literal text escaped. `$FILE_PATH$`,
`$LINE$` and `$MESSAGE$` are required, and `$COLUMN$` is optional. Relative
problem paths resolve against the tool's working directory. Numeric line
and column values are kept as the tool printed them.
[Output filter](../crates/tempest-watchers/src/filter.rs)

A rule auto-disables only when it cannot run because the program is missing,
spawning fails, the working directory is invalid or a macro is unresolved.
A non-zero exit is a normal result. It produces `Finished` with the exit
status and any parsed problems, and the rule stays enabled.

Auto-disable is session-only. `enable(rule)`, a restart, or an edit that
changes the rule clears it. Reloads happen on watcher events for the config
file or on `Rescan`. If a changed config fails to load, the previous rules
stay in effect.

An engine host can call `Watchers::set_paused(true)` to hold tool launches.
The engine keeps collecting and coalescing file changes while running tools
finish. Calling `set_paused(false)` resumes launches for the queued changes.
The editor's Power Save toggle forwards to this pause control.

## Settings page

Open **Tools → File Watchers** in Settings to add, duplicate, remove or
enable a rule. With the list focused, Up and Down move between rules and
Space toggles the selected rule. Tab moves between form fields. Enter
applies the changes. During composition, Enter and Tab commit the marked
text and Escape clears it.

Use file globs to choose file types and include paths. Exclude globs narrow
the scope. Separate globs and output paths with semicolons. Use shell-style
quoting in Arguments to keep spaces or semicolons inside one argument. Use the
file and project macros shown in the form. A rule runs on save and external
changes. Enable **Auto-save edited files to trigger** to run it as you edit.
Auto-save starts off for each new rule.

Apply checks the name, program, globs, quoting, debounce and output filter.
If expanded output paths match the input globs, the form warns about a
potential repeat trigger. Apply writes `.tempest/watchers.json` atomically,
preserves comments and keeps untouched rules as written. Newly added rules
go at the end. Reopen Settings to load an edit made elsewhere.

Untrusted folders show rules read-only. Edit rules with literal semicolons in
globs or output paths directly in `.tempest/watchers.json`. Invalid
configuration shows its line and column and keeps the form closed.

## Errors and status

The status bar shows File Watchers when a rule fails, the engine disables a
rule, the configuration fails to reload, or Power Save pauses the watchers.
Click the status to see the reason and open the affected rule's Run tab
with **Show output**. **Re-enable** resumes a rule that could not start.
Configuration errors show the file, line and column. The previous rules
continue running while a configuration error remains.

An output filter sends parsed problems to the affected file's editor and
Problems. A run replaces that rule's previous problems. A clean run or
removing the rule clears them.

If Tempest refuses a run after trust is revoked, it stops the watcher engine
and shows one notice for the session. Tool and configuration failures use
the status bar.
