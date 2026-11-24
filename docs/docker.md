# Docker core

## Engine API and CLI decision

Tempest uses the Docker Engine HTTP API for resource operations and the Docker CLI for context discovery, SSH tunnels and interactive exec. The API provides structured progress, preserves listing fields and supports local connections without a CLI installation. An interactive exec session needs a local process for Tempest's PTY. The hybrid uses the Rust workspace's existing HTTP, TLS and process dependencies.

| Option | Cost and limitations |
| --- | --- |
| CLI for every operation | Lowest implementation cost. Each refresh starts several processes. List formatting converts fields such as sizes and timestamps to display text. Pull and push status lines provide limited byte progress, and interactive progress is formatted for a terminal. |
| Hand-written Engine API only | Native Unix, TCP and TLS fit the current stack. SSH needs a tunnel or a new SSH dependency. Context resolution would depend on the CLI's private on-disk layout. Engine exec exposes an upgraded byte stream, which cannot serve as the local PTY process. |
| Engine API with Bollard | Supplies typed Engine calls and streams. It adds a generated API and further dependencies to audit. Context discovery, SSH integration and PTY exec still need separate support. |
| Engine API with targeted CLI use | Adds transport and response decoding in Tempest. SSH and named contexts require a local Docker CLI. Unix and direct TCP operations can run with the Engine alone. |

Exec or SSH without a local Docker CLI would reopen the decision about PTY integration and SSH dependencies. If structured image progress leaves scope, CLI-only becomes a lower-cost option.

## Connect and discover

Use `Endpoint::parse` for host URLs or `Endpoint::context` for a named context. Set `TlsFiles` on an `Endpoint::Tcp` for mutual TLS. `Docker::connect` takes an endpoint and a `DockerEnv` with the project root, trust store, PATH and Docker config directory.

| `Endpoint` kind | Engine transport | CLI connection flags for exec |
| --- | --- | --- |
| `Unix` | Local Unix socket | `-H unix://PATH` |
| `Tcp` | Plain TCP, or mutual TLS using the given CA, certificate and private key files | `-H tcp://HOST:PORT`, with `--tlsverify --tlscacert … --tlscert … --tlskey …` for TLS |
| `Ssh` | CLI `system dial-stdio` tunnel | `-H ssh://[USER@]HOST[:PORT]` |
| `Context` | CLI `context inspect NAME` selects Unix, TCP, mutual TLS or a tunnel once during connect. | The flags for the resolved endpoint above. |

Reconnect with the named context to pick up changes to its endpoint or TLS paths. The connected client uses the resolved endpoint for API requests, tunnel re-dials, CLI exec and registry credential checks.

An endpoint must answer the unversioned `GET /_ping` with status 200 and an `API-Version` header. The client uses the lower of the daemon version and 1.47 for subsequent paths. A version below 1.41 returns `DockerError::UnsupportedApiVersion`. Ordinary calls have a ten-second deadline from submission. Buffered calls reuse an available keep-alive connection or open a separate connection if another call is using it. A connection closed before dispatch gets one re-dial. The client never replays a request after dispatch. [Docker Engine API v1.47](https://docs.docker.com/reference/api/engine/version/v1.47/)

Pass environment values to `DiscoveryEnv`. `default_endpoint` chooses a valid `DOCKER_HOST`, then a valid `DOCKER_CONTEXT`, then the CLI's active context, then the first existing socket. For a TCP `DOCKER_HOST`, a non-empty `DOCKER_TLS_VERIFY` enables verified TLS. The client reads `ca.pem`, `cert.pem` and `key.pem` from `DOCKER_CERT_PATH` or the supplied Docker config directory. Trust or CLI lookup failure skips the active-context probe. `contexts` lists the CLI's named contexts and returns `ContextSummary` entries. The UI owns saving user-added connections.

`existing_sockets` probes these locations in order.

1. `~/.docker/run/docker.sock` for Docker Desktop
2. `DiscoveryEnv.system_socket`, which defaults to `/var/run/docker.sock`
3. `~/.colima/default/docker.sock`
4. `~/.orbstack/run/docker.sock`
5. `$XDG_RUNTIME_DIR/docker.sock` when supplied

CLI operations require a trusted canonical project root. The core reloads trust when building a command and immediately before spawning it. Context discovery, SSH dialing, credential helpers and exec use the caller's PATH and Docker config directory. The core clears `DOCKER_HOST`, `DOCKER_CONTEXT`, `DOCKER_TLS_VERIFY`, `DOCKER_CERT_PATH` and `DOCKER_API_VERSION` from the child environment. Direct socket and TCP API calls can run for untrusted roots.

SSH authentication must work without interactive prompts. Configure the Docker CLI's SSH credentials and host verification in advance. Tunnel errors and timeouts include collected stderr. Authenticated pull and push diagnostics use fixed summaries to protect credentials.

## Operations

Paths in the table follow the negotiated `/vMAJOR.MINOR` prefix.

| `Docker` method | Engine request and result |
| --- | --- |
| `containers` | `GET /containers/json?all=1` lists running and stopped containers as `Container` values with `Port` entries. |
| `images` | `GET /images/json` returns `Image` values. |
| `networks` | `GET /networks` returns `Network` values. |
| `volumes` | `GET /volumes` returns `Volume` values. |
| `compose_projects` | Groups the container listing by `com.docker.compose.project` into `ComposeProject` values. Working directory and config files come from Compose labels. The standalone `compose_projects` function accepts a container slice. |
| `start` | `POST /containers/{id}/start` |
| `stop` | `POST /containers/{id}/stop`, optionally with `t` for the grace period |
| `restart` | `POST /containers/{id}/restart`, optionally with `t` for the grace period |
| `remove` | `DELETE /containers/{id}?force=…&v=…` using `RemoveOptions` |
| `logs` | `GET /containers/{reference}/json` reads `Config.Tty` and the container ID. The `Logs` stream opens with `GET /containers/{id}/logs?follow=1&stdout=1&stderr=1&timestamps=1&tail=…`. `Tail` selects all or the last N lines. |
| `pull` | `POST /images/create?fromImage=…&tag=…` pulls an image. The default tag is `latest`. Digest pulls omit the tag. Requests carry `X-Registry-Auth`. |
| `push` | `POST /images/{name}/push?tag=…` pushes an image tag. The default tag is `latest`. Requests carry `X-Registry-Auth`. |
| `exec` | Runs `docker <connection flags> exec -it [-e TERM=<term>] <container> <argv…>` in a [Tempest PTY](process-and-pty.md). |
| `cli_spec` | Builds a trusted pipe-spawn command spec with the resolved endpoint flags and Docker CLI environment. |

Lifecycle calls map HTTP 304, 404 and 409 to `DockerError::AlreadyInState`, `DockerError::NotFound` and `DockerError::Conflict`. Stop and restart add the grace period to the request deadline. Without an explicit grace period, they use the inspected container shutdown timeout for the deadline and leave the daemon in charge of shutdown timing. A missing or indefinite timeout adds ten seconds to the deadline. Restart adds another ten seconds for the start.

Read `Logs::events` or `Progress::events` regularly. Each bounded `Receiver` holds 64 data events and reserves a slot for a terminal event. `LogEvent` separates stdout and stderr for non-TTY containers and returns raw terminal bytes for TTY containers. Pull and push use `ProgressEvent` to report status and optional byte counts and end with a finish or failure event. Dropping a stream handle closes its connection. Dropping `Docker` closes every open stream with a client-closed failure and joins its worker. Buffered HTTP responses have a 16 MiB limit. Each multiplexed log frame and JSON progress line has a 1 MiB limit.

For `exec`, supply the container, command arguments, optional terminal type and initial size in `ExecRequest`. The PTY session accepts input and terminal resize requests. Dropping the session terminates only the local Docker CLI. The daemon manages the process inside the container.

Remote scripts and tests use pipe-based execution with cancellation inside the
container. [Remote interpreters](remote-interpreters.md)

## Registry credentials and limits

Pull and push read `config.json` from the supplied Docker config directory. It selects a registry-specific `credHelpers` entry, otherwise `credsStore`, otherwise `auths`. `auths` accepts legacy keys with a URL scheme or path and matches them by registry host and port. A credential helper receives the server key on stdin through its `get` command. Docker Hub uses `https://index.docker.io/v1/` for lookup, helper input and the auth payload. Without credentials, each request carries an empty auth object. Non-empty credentials require a Unix socket, SSH, verified TLS or a loopback TCP daemon. Authenticated image transfer errors redact remote diagnostic text. [Docker credential helper protocol](https://docs.docker.com/reference/cli/docker/login/#credential-helper-protocol)

The core supports Unix hosts, pulls and pushes with existing credentials, and Compose project listings. Image builds, Compose actions and registry login are outside its scope. Contexts that specify `SkipTLSVerify: true` are rejected.

## Tests

`cargo test -p tempest-docker` uses an in-process Engine fixture over Unix sockets and loopback TCP, including mutual TLS. CLI tests use a warmed dispatcher and assert child process teardown. Fixture provenance is in [fixtures/docker/README.md](../fixtures/docker/README.md).

Five live tests require both the ignored-test selector and `TEMPEST_DOCKER_LIVE=1`. Start a daemon and ensure it has the `alpine:latest` image locally for the container lifecycle, log and exec tests. They use the local CLI and Docker configuration to discover the daemon, and guards clean up their disposable containers. The public pull test also needs registry access.

```sh
TEMPEST_DOCKER_LIVE=1 cargo test -p tempest-docker --test docker live:: -- --ignored
```
