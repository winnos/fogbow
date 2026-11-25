# Project script core

`tempest-run` discovers scripts and launches package managers for approved
projects. [Public exports](../crates/tempest-run/src/lib.rs)

## Discovery

`discover_scripts` reads the root package and its declared workspace members
without starting a process. It keeps named, string-valued scripts in manifest
order. Manifests must be readable JSON objects of at most 1 MiB. Comments and
trailing commas are rejected.

The root may declare workspaces as an array or as an object with a packages
array. Literal relative directories and single-level patterns ending in
`/*` are supported. Wildcard matches are sorted, and duplicate canonical
directories appear once. Paths must resolve inside the project root.
[Discovery implementation](../crates/tempest-run/src/scripts.rs)

## Package manager selection

`detect_package_manager` walks from the package directory up to the canonical
project root. At each directory it checks the packageManager field first.
If the value is missing or unrecognized, it checks lockfiles in this order.

1. pnpm-lock.yaml
2. yarn.lock
3. bun.lock, then bun.lockb
4. package-lock.json, then npm-shrinkwrap.json

The first match wins and the fallback is npm. `command_line` passes the
script name as one argument after run. It rejects empty names and names that
start with a dash. [Selection implementation](../crates/tempest-run/src/manager.rs)

## Running a script

On Unix, `run_script` uses a `RunRequest` with the project root, package
directory, declared script name and caller-supplied PATH. It reloads persisted
trust before looking up the script and again before launching the manager.
The canonical package directory must be inside the approved project root.
The manager starts in that package directory with the supplied PATH.
[Execution implementation](../crates/tempest-run/src/run.rs)

Use `run_script_on` or `run_command_on` to run through a selected interpreter.
Output streams through the same process events, and cancellation also stops the
remote workload. [Remote interpreters](remote-interpreters.md)

The returned process streams stdout and stderr separately and sends the exit
code or signal after both streams drain. Drain events regularly. Its kill
handle and dropping the process both request termination of the group, with
SIGTERM followed by SIGKILL after a two-second background grace if needed.
The interactive terminal core is the pty module of tempest-process.
[Process runner and PTY core](process-and-pty.md)

## Run configurations

`tempest-run` owns `RunConfiguration` and `Target`, which `tempest-runany`
re-exports and `tempest-scaffold` uses to describe the dev script.
[Model](../crates/tempest-run/src/config.rs) · [Run Anything core](run-anything.md) · [Project scaffold](project-scaffold.md)
