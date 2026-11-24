# Remote Node interpreters

## Execution decision

Tempest uses pipe-spawned CLI commands for remote scripts and tests. Docker
connections keep the existing Engine and CLI split. The Engine discovers a
running Compose service, and `Docker::cli_spec` supplies the resolved endpoint,
TLS flags and CLI environment for each launch and cancel command. Pipe spawning
reuses the process runner's separate stdout and stderr streams. [Docker core](docker.md) · [Process runner](process-and-pty.md)

| Option | Cost and limitations |
| --- | --- |
| Pipe-spawned CLI | Reuses the existing stream and exit status handling. Requires a local Docker or SSH executable and a separate command to stop a remote workload. |
| Docker Engine exec | Could remove the CLI dependency for direct Engine connections. It would require exec stream demultiplexing, exit inspection, and a way to stop the remote process group. SSH would still need its own transport. |
| Docker PTY exec | Supports interactive input and resizing. Terminal output combines the streams, and dropping the session terminates the local Docker client while the daemon manages the workload. |

Revisit Engine exec if removing the local Docker CLI becomes a requirement or
process startup becomes a measured cost. Interactive remote runs would reopen
the choice of transport and terminal integration.

## Connect and run

The caller supplies an `Interpreter` and passes it to
`Remote::connect(&Interpreter, &DockerEnv)`. The environment supplies the local
project root, trust store, CLI PATH and Docker configuration directory.
Connection validates the interpreter and sets up its project path map. A local
interpreter delegates to the existing local runner. [Interpreter model](../crates/tempest-interpreter/src/model.rs) · [Connection and spawn](../crates/tempest-interpreter/src/remote.rs)

| Interpreter | Launch | Cancel |
| --- | --- | --- |
| `Local` | Existing local subprocess. | Signal the local process group. |
| `Container` | `docker <flags> exec -w <cwd> [-e NAME]… <container> <node> -e <launcher> -- <token> <program> <args…>` | `docker <flags> exec <container> <node> -e <killer> -- <token>` |
| `Image` | `docker <flags> run --rm --init --name tempest-<token> --mount <mount> -w <cwd> [-e NAME]… <image> <program> <args…>` | `docker <flags> rm -f tempest-<token>` |
| `Compose` | Same `exec` command as `Container`, using the resolved container ID. | Run the same killer against that ID. |
| `Ssh` | `ssh -T -o BatchMode=yes [-p <port>] -- [<user>@]<host> '<command>'` | Use the same SSH prefix with the quoted `<node> -e <killer> -- <token>` command. |

The image bind mount is one argument,
`type=bind,"source=<local_root>","target=<remote_root>"`. The daemon must see the
source path. `Interpreter::Image` has no `node` field. Programs and Node shebangs
resolve using the image's PATH. Image cancel retries when Docker prints
`No such container` on stderr, including when it exits with code zero. It
retries every 500 ms for up to five seconds, then treats a still-missing
container as already removed. [Argument builders](../crates/tempest-interpreter/src/wrap.rs) · [Kill handling](../crates/tempest-interpreter/src/running.rs)

Compose resolves a running container once at connect, using the project and
service labels. It prefers replica 1 when several containers match. A recreated
service can leave the stored ID stale. The next run surfaces the CLI exit and
`No such container` on stderr. Reconnect to resolve the replacement.

The SSH launch command uses `cd -- '<cwd>' && exec env 'NAME=value' …`, followed
by the individually shell-quoted Node launcher and program arguments. SSH
requires a POSIX-compatible login shell and prompt-free authentication.
Csh-style login shells are unsupported. The test runner forwards its marker
and, for Mocha, the report path. Docker receives variable names in argv and the
values through the CLI environment. SSH puts forwarded values in the remote
command. Forwarding `PATH`, `DOCKER_*`, `TMPDIR`, `TMP` and `TEMP` is refused.
[Argument validation](../crates/tempest-interpreter/src/model.rs)

## Paths and test reports

The path map pairs the canonical local project root with one absolute remote
root. Mapping is lexical and compares path components after resolving `.` and
`..`. Outbound paths outside the local root are refused. Inbound test paths
outside the remote root are dropped with a stderr note naming the path. Inside
the mapped root, Tempest maps reported paths back before local canonicalization
and scope filtering. File markers, report entries and failure locations use
local paths. Raw stdout and stderr keep the runner's original text.
[Path map](../crates/tempest-interpreter/src/path_map.rs) · [Test execution](../crates/tempest-test/src/run.rs)

Use the real, non-symlinked path inside the container for `remote_root`. Jest
reports realpaths, so a symlinked root can put every result outside the mapping.
Container and SSH runs expect the same project tree to be visible at both roots
through a bind mount or a shared filesystem.

`tempest_test::run_on` supports Jest, Vitest and Mocha. Remote coverage is
unavailable. Detection reads the host project tree, including its executable
`node_modules/.bin` entry, and launches the mapped path. Dependencies installed
only in the container are unsupported. The project tree, including dependencies
with native components, must be usable on the target platform. [Runner detection](test-runner.md)

For remote runs Tempest creates `<root>/.tempest-<token>/` exclusively with mode
`0700`. It writes an internal `.gitignore` containing `*` before writing the
reporter. The ignore file hides the staging contents from Git status and
project walks that load nested ignore files. A container UID that cannot
enter the directory cannot load the reporter, and the run fails. The runner
writes its report into the shared directory, which Tempest reads locally.
The staging directory is removed on completion, cancellation, drop and error.
Cancellation waits up to ten seconds for the remote kill before staging is
removed. Tempest emits a stderr note if the kill fails or times out. An app
crash can leave a staging directory behind.

## Trust and cancellation

The canonical project root must be trusted before connecting and before
spawning. Sequential test jobs reload trust before each launch. The prebuilt
kill spec is the exception. It can run after trust is revoked because it targets
only the token or named container of a workload that was started under trust.
Rechecking trust during cancellation could leave that workload running.

For container, Compose and SSH runs, the bundled Node launcher starts a separate
remote process group and publishes a token-scoped PID file. The killer writes a
cancel tombstone and signals that process group. An early kill or a kill racing a
normal exit can leave a zero-byte tombstone in the remote temp directory. An
app crash or a dropped connection can leave the remote process running.
[Node launcher](../crates/tempest-interpreter/src/remote/launcher.js) · [Node killer](../crates/tempest-interpreter/src/remote/killer.js)

## Run configurations

Route `Target::Script` to `tempest_run::run_script_on` and `Target::Command` to
`tempest_run::run_command_on`. Script runs use the selected package manager on
the interpreter. Command runs require `/bin/sh` on the target to evaluate the
shell line. The public `History::record` records entries without a package
directory. An `execute_on` integration in `tempest-runany` and package-aware
history are follow-ups. [Run integration](../crates/tempest-run/src/remote.rs) · [Run Anything core](run-anything.md)

## Follow-ups

WSL is a later target. A possible path is `wsl.exe -d <distro> --cd <cwd> --`,
with Windows drives mapped under `/mnt/<drive>` and the same Node launcher.
It depends on non-Unix run support in `tempest-run` and `tempest-test`.

Compose one-off runs via `docker compose run`, stopping workloads when launcher
stdin reaches EOF, remote-side runner resolution and file sync each require
separate work.

## Tests

The default suites use fake Docker and SSH clients, a fake Engine, and a real
Node launcher and killer through the fake clients. The Jest, Vitest and Mocha
integration tests use fake runner reports and cover local path mapping,
cancellation and trust revocation.

```sh
cargo test -p tempest-interpreter -p tempest-run -p tempest-test
```

The Docker live tests require a reachable daemon and `node:22-alpine` locally.
The live Jest tests also require the fixture's `node_modules` for Linux and
the image's architecture. If the host platform differs, run the fixture
prepare script in the image so native dependencies match. The preparation
step uses the npm registry. [Jest fixture](../fixtures/jest-sample/README.md)

```sh
docker run --rm --pull=never --mount "type=bind,source=$(pwd)/fixtures/jest-sample,target=/work" -w /work node:22-alpine sh ./prepare.sh
TEMPEST_DOCKER_LIVE=1 cargo test -p tempest-interpreter --test interpreter live:: -- --ignored --nocapture
TEMPEST_DOCKER_LIVE=1 cargo test -p tempest-test --test test remote_live:: -- --ignored --nocapture
TEMPEST_SSH_LIVE='ssh://user@host:22' cargo test -p tempest-interpreter --test interpreter live::live_ssh_cancel_stops_the_remote_process_group -- --ignored --exact --nocapture
```

The SSH live test also needs Node on the host and SSH access without prompts.
These live-only assumptions remain **UNVERIFIED**.

1. Docker `exec -e NAME` and `run -e NAME` copy the value from the CLI environment.
2. SSH `--` ends option parsing, and a remote process started without a PTY
   can outlive the local SSH client.
3. Killing the local `docker exec` client leaves the process in the container running.
