# Run Anything core

`fogbow-runany` discovers package scripts, ranks runnable suggestions, and starts a selected target under a trusted project root. The caller supplies the project, any run configurations, and the per-user app-support directory. [Public API](../crates/fogbow-runany/src/lib.rs)

In the desktop app, use **Edit Configurations…** to set up a run, the Run
selector to choose it, and the **Run** tool window to see its output.
Configured shell commands use this core for execution. Its suggestions and
history are APIs for library callers.
[Desktop run configurations](run-scripts.md#create-and-run-configurations)

## Input grammar

Call `Catalog::discover` with the project root to find scripts from `package.json` and declared workspace members without starting a process. The catalog uses the detected package manager for each package. Root scripts display as `<manager> run <script>`. A workspace script appends ` (<package>)`, using the root-relative directory when the package has no name. Empty and dash-leading script names are omitted.

`parse` trims the input and classifies it in this order.

| Input | Classification |
| --- | --- |
| Blank or whitespace only | `Input::Empty`. |
| Exactly three `shlex` words `<manager> run <script>`, matching the root package's detected manager and a declared catalog script in that package | `Input::Script`. Quoting and repeated whitespace may still produce those three words. |
| Any other nonblank line | `Input::Command` with the trimmed line. This includes a different manager, manager shorthand, extra arguments, undeclared scripts, and unbalanced quotes. |

Command execution passes the classified text to `/bin/sh -c` so the POSIX shell handles pipes, redirects, expansions, and other shell syntax. A typed command starts in the project root. The core recognizes no special prefixes. For example, `open` is an ordinary command resolved by the shell and PATH.

## Suggestions

Pass a `Query` to `suggest` with the input, catalog, caller-supplied configurations, history entries, and result limit. Each `RunConfiguration` provides a display name and a `Target`. `Target::Script` selects a declared script by package directory and name. `Target::Command` supplies a shell line and working directory. The caller owns configuration storage so its configuration model can choose the format.

The candidates are recent commands, configured names, and catalog script display strings. A script or configuration history entry promotes the current candidate with the same kind and display to `Source::Recent`, keeping its target. When a script entry includes a package directory, that directory must also match. Removed or renamed candidates drop out of the suggestions. Recent commands run from the project root.

For nonblank input, ranking uses this order.

1. Exact display match, then prefix match, then fuzzy match. Exact and prefix comparisons are case-sensitive. Fuzzy matching uses `SkimMatcherV2` without diacritic folding.
2. Higher fuzzy score first among fuzzy matches.
3. Recent, then configuration, then catalog script.
4. Most recent run first among history entries.
5. Display text in ascending order.

For blank input, recent entries sort by last run, followed by configurations in caller order and scripts in discovery order. `Suggestion::matched` gives UTF-8 byte ranges in the display text for highlighting. If no candidate exactly matches a nonblank query, the final suggestion has `Source::Typed` and uses the target from input classification. The result limit reserves one slot for it when the limit is positive.

## History and privacy

`History::open` locates `<app-support>/run-anything/v1/<canonical-root-SHA256>.json`. The filename hashes the canonical project's platform-encoded path bytes in lowercase hexadecimal. The `run-anything` directory is created with mode `0700` on Unix and new JSON files with mode `0600`. A sibling `.lock` serializes updates before atomic publication. Execution rejects a history handle opened for a different canonical project root before spawning.

The file is a JSON object with `version: 1` and an `entries` list. Each entry stores `line`, `kind` (`script`, `command`, or `config`), `last_run_ms` (Unix epoch milliseconds), and `count`. Script runs also store `package_dir` relative to the canonical project root. The line is the suggestion's display text, including the package label for workspace scripts. Recording matches by kind, display text, and the script's package directory. It moves that entry to the front, increments its count, and retains at most 50 entries. Entries written without `package_dir` still load and match by kind and display. A subsequent script run can carry the legacy count forward under its package identity. Missing, corrupt, or unknown-version history reads as empty.

An ASCII space at the start of the raw query skips recording for any suggestion selected from that query. Callers can also pass `None` in `ExecuteRequest::history` to skip recording. The history store filters empty display text, lines starting with an ASCII space, and lines containing any of these forms.

- Assignment-shaped `NAME=value` words, including leading or inline assignments and the `export NAME=value` and `env NAME=value` forms.
- `--password`, `--passwd`, `--token`, `--secret`, or `--api-key` flags with a separate value or an attached `=value`.
- Attached short password flags such as `-p<value>`.
- `Authorization:` headers or `Bearer` tokens.
- URLs with `user:password@` in the authority.

## Execution

On Unix, `execute` takes an `ExecuteRequest` and the project's `TrustStore`. The command route canonicalizes the project root, reloads persisted trust, and canonicalizes the working directory. It accepts the root and directories inside it, including symlinks whose resolved directory stays inside. It reloads trust again immediately before spawning `/bin/sh -c`. A script target uses `fogbow_run::run_script`, which applies the same trust double-check and validates that the package is inside the root and the script is declared. Containment applies to the initial working directory. The selected command runs with the user's filesystem permissions.

Both routes return `Started` with a `fogbow_process::Running` handle. Drain its stdout and stderr events to receive the exit status. The process runs in its own group, so requesting termination or dropping the handle signals that group. History is recorded after a successful spawn. A failed spawn creates no history entry. If recording fails, `Started::history` reports the error and the process remains available through the handle.

The script route always supplies `run` and the script name to the detected manager, starts in the package directory, and overrides only `PATH` in the inherited environment. Use the shell route for extra script arguments or a command configuration with its own working directory. Both routes use pipes for output and closed stdin. Interactive PTY sessions are outside this core's console interface. [Project script core](run-scripts.md) · [Process runner](process-and-pty.md)

`execute_with_env` accepts additional environment variables for both script and
command targets. The request's `PATH` takes precedence over an extra `PATH`
entry. The same trust, working-directory and history rules apply.
[Execution implementation](../crates/fogbow-runany/src/execute.rs)
