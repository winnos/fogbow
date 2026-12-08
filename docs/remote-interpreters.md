# Remote Node interpreters

## Execution decision

Fogbow runs remote scripts and tests through a local SSH executable. Pipe spawning
reuses the process runner's separate stdout and stderr streams and exit status
handling. A separate SSH command stops the remote workload. Interactive remote
runs would reopen the choice of transport and terminal integration. [Process runner](process-and-pty.md)

## Connect and run

The caller supplies an `Interpreter` and passes it to
`Remote::connect(&Interpreter, &InterpreterEnv)`. The environment supplies the
local project root, trust store and CLI PATH.
Connection validates the interpreter and sets up its project path map. A local
interpreter delegates to the existing local runner. [Interpreter model](../crates/fogbow-interpreter/src/model.rs) · [Connection and spawn](../crates/fogbow-interpreter/src/remote.rs)

| Interpreter | Launch | Cancel |
| --- | --- | --- |
| `Local` | Existing local subprocess. | Signal the local process group. |
| `Ssh` | `ssh -T -o BatchMode=yes [-p <port>] -- [<user>@]<host> '<command>'` | Use the same SSH prefix with the quoted `<node> -e <killer> -- <token>` command. |

The SSH launch command uses `cd -- '<cwd>' && exec env 'NAME=value' …`, followed
by the individually shell-quoted Node launcher and program arguments. SSH
requires a POSIX-compatible login shell and prompt-free authentication.
Csh-style login shells are unsupported. The test runner forwards its marker
and, for Mocha, the report path. SSH puts forwarded values in the remote command.
Forwarding `PATH`, `DOCKER_*`, `TMPDIR`, `TMP` and `TEMP` is refused.
[Argument builder](../crates/fogbow-interpreter/src/wrap.rs) · [Argument validation](../crates/fogbow-interpreter/src/model.rs)

## Paths and test reports

The path map pairs the canonical local project root with one absolute remote
root. Mapping is lexical and compares path components after resolving `.` and
`..`. Outbound paths outside the local root are refused. Inbound test paths
outside the remote root are dropped with a stderr note naming the path. Inside
the mapped root, Fogbow maps reported paths back before local canonicalization
and scope filtering. File markers, report entries and failure locations use
local paths. Raw stdout and stderr keep the runner's original text.
[Path map](../crates/fogbow-interpreter/src/path_map.rs) · [Test execution](../crates/fogbow-test/src/run.rs)

Use the real, non-symlinked path on the SSH host for `remote_root`. Jest
reports realpaths, so a symlinked root can put every result outside the mapping.
SSH runs expect the same project tree to be visible at both roots through a
shared filesystem.

`fogbow_test::run_on` supports Jest, Vitest and Mocha. Remote coverage is
unavailable. Detection reads the host project tree, including its executable
`node_modules/.bin` entry, and launches the mapped path. The project tree,
including dependencies with native components, must be usable on the target
platform. [Runner detection](test-runner.md)

For remote runs Fogbow creates `<root>/.fogbow-<token>/` exclusively with mode
`0700`. It writes an internal `.gitignore` containing `*` before writing the
reporter. The ignore file hides the staging contents from Git status and
project walks that load nested ignore files. The SSH user needs access to the
staging directory to load the reporter. The runner
writes its report into the shared directory, which Fogbow reads locally.
The staging directory is removed on completion, cancellation, drop and error.
Cancellation waits up to ten seconds for the remote kill before staging is
removed. Fogbow emits a stderr note if the kill fails or times out. An app
crash can leave a staging directory behind.

## Trust and cancellation

The canonical project root must be trusted before connecting and before
spawning. Sequential test jobs reload trust before each launch. The prebuilt
kill spec is the exception. It can run after trust is revoked because it targets
only the token of a workload that was started under trust.
Rechecking trust during cancellation could leave that workload running.

For SSH runs, the bundled Node launcher starts a separate
remote process group and publishes a token-scoped PID file. The killer writes a
cancel tombstone and signals that process group. An early kill or a kill racing a
normal exit can leave a zero-byte tombstone in the remote temp directory. An
app crash or a dropped connection can leave the remote process running.
[Node launcher](../crates/fogbow-interpreter/src/remote/launcher.js) · [Node killer](../crates/fogbow-interpreter/src/remote/killer.js) · [Kill handling](../crates/fogbow-interpreter/src/running.rs)

## Run configurations

Route `Target::Script` to `fogbow_run::run_script_on` and `Target::Command` to
`fogbow_run::run_command_on`. Script runs use the selected package manager on
the interpreter. Command runs require `/bin/sh` on the target to evaluate the
shell line. Local script execution in `fogbow-runany` records the package
directory when history is enabled. The public `History::record` records
entries without a package directory. Remote execution through `fogbow-runany`
and passing package identity to `History::record` remain follow-ups.
[Run integration](../crates/fogbow-run/src/remote.rs) · [Run Anything core](run-anything.md#history-and-privacy)

## Follow-ups

WSL is a later target. A possible path is `wsl.exe -d <distro> --cd <cwd> --`,
with Windows drives mapped under `/mnt/<drive>` and the same Node launcher.
It depends on non-Unix run support in `fogbow-run` and `fogbow-test`.

Stopping workloads when launcher stdin reaches EOF, remote-side runner
resolution and file sync each require separate work.

## Tests

The default suites use a fake SSH client and exercise the real Node launcher
and killer through it. The Jest, Vitest and Mocha
integration tests use fake runner reports and cover local path mapping,
cancellation and trust revocation.

```sh
cargo test -p fogbow-interpreter -p fogbow-run -p fogbow-test
```

The SSH live test needs Node on the host and SSH access without prompts.

```sh
FOGBOW_SSH_LIVE='ssh://user@host:22' cargo test -p fogbow-interpreter --test interpreter live::live_ssh_cancel_stops_the_remote_process_group -- --ignored --exact --nocapture
```

The live-only assumptions remain **UNVERIFIED**. SSH `--` ends option parsing,
and a remote process started without a PTY can outlive the local SSH client.
