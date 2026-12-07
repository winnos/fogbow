# Plugin host core

`fogbow-plugins` is the GPUI-free backend for plugin discovery, local
installation, capability grants and process supervision. The caller supplies
the app-support directory, an optional bundled directory and the Fogbow engine
version. Process supervision is available on Unix. [Public API](../crates/fogbow-plugins/src/lib.rs)

## Manifest

Place `fogbow-plugin.json` at the root of the plugin directory. Use JSON
objects with the field names shown below. Unknown fields are rejected, including
in nested objects. `id`, `version`, `name` and `engines.fogbow` are required.
`description` and `main` are optional. Omitted `capabilities`, `contributes`
and individual contribution lists are empty. Omit `main` for a declarative
plugin. If `main` is present, supply both `command` and `args`, even when the
argument list is empty.

For compatibility with the former name Tempest, ship both `fogbow-plugin.json` with `engines.fogbow` and `tempest-plugin.json` with `engines.tempest`.
Fogbow prefers the current filename. When both engine keys are present,
`engines.fogbow` takes precedence.

```json
{
  "id": "example.greeting",
  "version": "1.0.0",
  "name": "Greeting",
  "engines": { "fogbow": "^0.1.0" },
  "main": { "command": "bin/plugin", "args": [] },
  "capabilities": ["notifications"],
  "contributes": {
    "commands": [{ "id": "example.greeting.say-hello", "title": "Say Hello" }]
  }
}
```

- An ID is `publisher.name`. Each side has up to 64 bytes and consists of
  lowercase ASCII letters or digits, with single hyphens allowed between
  nonempty runs. The `fogbow` publisher is reserved for bundled plugins.
  During discovery the directory basename must equal the ID.
- `version` is strict SemVer, including major, minor and patch. The core and
  optional prerelease must round-trip through `nodejs-semver` as written.
  Whitespace, a leading `v` and leading zeroes in numeric core or prerelease
  identifiers are rejected. Optional build metadata uses nonempty dot-separated
  identifiers of ASCII letters, digits or hyphens. Build identifiers can have
  leading zeroes. The parser's size and numeric limits apply.
- `engines.fogbow` is a nonblank npm-style `nodejs-semver` range. It supports
  forms such as `^0.1.0` and comparator sets with `||` alternatives. The
  supplied Fogbow version must satisfy the range. Prereleases are excluded
  by default, so `0.1.0-dev` falls outside `^0.1.0`.
- `notifications` is the only recognized capability. An unknown name makes
  the manifest invalid. Repeated declarations collapse to one capability.
- `main.command` and all contribution file references must be nonempty,
  relative paths without `.` or `..` components. Each must resolve to a
  regular file inside the canonical plugin root. On Unix, `main.command` must
  have an execute bit. The manifest itself and theme files each have a 1 MiB
  read limit.

| Contribution list | Entry fields and validation |
| --- | --- |
| `themes` | `id`, `label`, `path`. The file at `path` must contain a JSON object. |
| `grammars` | `language`, `extensions` (strings), `path`, optional `highlights`. Both paths name existing files when supplied. |
| `languageServers` | `id`, `languages` (strings), `command`, `args` (strings). The command names an existing regular file. |
| `commands` | `id`, `title`. The ID starts with the plugin ID followed by a dot. |

Themes, grammars, highlights and language server definitions are validated
metadata for callers. The core routes declared commands to a running plugin
through `command/execute`.

## Discovery, state and grants

The per-user store uses these paths under `<app-support>/plugins/`.

| Path | Contents |
| --- | --- |
| `installed/<id>/` | User plugin directory with its manifest and files. |
| `.staging/` | Temporary install and uninstall directories. Discovery sweeps leftovers when it can acquire the existing lock without waiting. |
| `state.json` | Persisted enablement, grants and crash-disable versions. |
| `state.lock` | Stable file lock used to serialize mutations before atomic state writes. |

The bundled directory is read-only to the store. Discovery scans its immediate
non-hidden directories before checking the user directory. A valid bundled
plugin takes precedence over a duplicate user ID. The registry lists valid
plugins by ID and reports typed diagnostics for rejected manifests and
unreadable source directories or entries. Discovery continues with readable
entries and treats a missing source as empty. Bundled plugins default to
enabled and can be disabled. Uninstall is available for user plugins, which
default to disabled.
Discovery deliberately follows symlinks placed inside the user's own
`installed/` directory, where projects cannot create store entries.

`state.json` is a JSON object with `version` set to `1` and a `plugins` map
keyed by ID. Each entry can contain `enabled` (boolean), `granted` (capability
names) and `crashDisabled` (the exact manifest version string). A matching
`crashDisabled` takes precedence over `enabled`. Missing, invalid or
unknown-version state reads as empty. Before writing from those defaults, the
store moves an invalid or unknown-version file to a unique
`state.json.unreadable-<n>` sibling under `state.lock`.

Grants are independent of enablement. A process receives the intersection of
its declared capabilities and its stored grants. User plugins default to no
grants. Bundled plugins default to all declared capabilities until an explicit
list exists. An empty list overrides that default. The store ignores unknown
names in persisted grants and filters out undeclared ones. Launches, including
restarts, use fresh discovery results for grants and manifest data.

## Install from an archive

`Store::install_archive` takes a local gzip-compressed tar archive and an
`ArchiveLimits` value. Put the manifest and plugin files directly at the tar
root. The manifest supplies the installed directory name. The operation rejects
reserved user IDs and any destination entry that already exists under either
the bundled directory or `installed/`.

- Tar metadata is handled by the parser. The extractor strips leading `./`
  components and rejects GNU and PAX sparse entries. It skips a bare `./`
  directory and entries whose basename begins with `._`. For the remaining
  entries it accepts regular files and directories and rejects links and
  special files.
- Archive paths must be valid UTF-8 without control characters. Absolute paths,
  platform prefixes, parent traversal and interior `.` components are rejected.
  The extractor checks normalized paths for case-insensitive duplicates.
- The defaults allow 10,000 entries yielded by the tar parser, 64 MiB per
  regular file and 256 MiB of total regular-file payload. The decompressed
  stream also has a budget of `total_bytes + entries × 1024 + 1 MiB` for tar
  headers, padding and metadata. It is drained after the tar end marker to
  validate all gzip members.
- On Unix, staged regular files get mode `0755` when any original execute bit
  was set, otherwise `0644`. The extractor syncs its files and directories.

An initial gzip or tar-header read failure is reported as `NotAnArchive`.
Later read failures are I/O errors, with decompression budget exhaustion
reported as `ArchiveTooLarge`. Under `state.lock`, the store validates the
staged manifest as a user plugin, clears stale state for the ID, then publishes
the directory by rename and syncs `installed/`. A new installation is disabled
with no grants. Uninstall clears state and moves the user directory to staging
for removal, even if its manifest fails validation. Use `PluginHost::uninstall`
for a running plugin so it stops before removal.

## Project requirements

Put required IDs in `<project-root>/.fogbow/plugins.json`.

```json
{ "required": ["example.greeting"] }
```

The object contains only the `required` array of strings. Files larger than
1 MiB produce a `RequiredError` diagnostic. `suggestions` takes an existing
registry and returns notices for missing and disabled plugins in file order,
distinguishing user-disabled and crash-disabled entries. Enabled plugins
produce no notice. Repeated valid IDs are considered once, and invalid IDs
yield indexed errors while the rest of the list is
processed. A missing file yields no notices or errors. The file only drives
suggestions. The project is outside the plugin discovery paths, and suggestions
read no trust state and perform no installs, state changes or launches.

## Protocol

The host starts enabled plugins with a `main` directly, using the manifest
arguments, the plugin root as the working directory and the inherited
environment. The process has piped stdin, stdout and stderr. Use stdin and
stdout for Content-Length framed JSON-RPC 2.0, and stderr for diagnostics.

| Direction | Method | Payload and result |
| --- | --- | --- |
| Host request | `initialize` | Params contain `protocolVersions: [1]`, `hostVersion`, `pluginId` and `grantedCapabilities`. Reply with `{"protocolVersion": 1}` as the result. |
| Host notification | `initialized` | Params are `{}`. The host sends this after accepting the initialize result. |
| Host request | `command/execute` | Params contain `command` and `args`. The host checks that the plugin is running and declares the command ID before sending. The caller receives the plugin's result or RPC error code and message. |
| Plugin request | `host/showNotification` | Params contain a string `message` and `level` of `info`, `warning` or `error`. With the `notifications` capability the host emits a notification event and returns `null`. Missing capability yields `-32010` with `capability` and `method` in the error data. Invalid params with a grant yield `-32602`. |
| Host notification | `$/cancelRequest` | Params contain the pending request's `id`. The Router queues this on cancellation while the transport is open. |
| Host request | `shutdown` | Params are omitted. The host allows a bounded wait for the reply. |
| Host notification | `exit` | Params are omitted. Sent after the shutdown request completes or times out. |

A valid RPC error reply to `initialize`, a missing or invalid `protocolVersion`
in its result, or a version mismatch causes `Refused(IncompatibleProtocol)`.
The host tears down the process and ends supervision. Invalid framing or a
malformed RPC envelope closes the transport and follows the crash path.
Plugins should wait for `initialized` before making host requests.
`host/showNotification` returns `-32012` (plugin is not admitted) until the
host accepts the initialize result and once the instance starts stopping.

`PluginHost::new` returns a receiver that buffers up to 64 events per host.
When the queue is full, a notification request gets `-32011` (host event queue
is full) and queues nothing. State events may be dropped when the queue fills.
Use `PluginHost::state` to get the latest state. If the receiver is closed,
notification requests succeed and the events are discarded.

The host reuses `fogbow_lsp::rpc::Router` and relies on these behaviours.
[Router](../crates/fogbow-lsp/src/rpc.rs)

- Unknown request methods get `-32601` (Method not found).
- Dropping a pending request future, including on timeout, removes the pending
  request and queues `$/cancelRequest` with its ID on the open transport.
- Request handlers run synchronously on the reader task and must return without
  blocking.
- A plugin replying to a host request must echo its numeric `u64` ID.
- `close()` aborts the writer, closing the plugin's stdin even with other
  Router handles still alive.

## Timeouts and crash policy

The caller can override `Timeouts` and `RestartPolicy` through `HostOptions`.

| Default timeout | Budget |
| --- | --- |
| Handshake through sending `initialized` | 10 s |
| Command request | 10 s |
| `shutdown` request on stop | 2 s |
| Sending `exit` and observing leader exit on stop | 2 s |

A command timeout returns `HostError::Timeout` without stopping the plugin.
The supervisor counts handshake timeouts, unexpected leader exits regardless
of status, and transport closures as crashes. When the transport closes first,
it waits up to the exit budget to distinguish a leader exit from a transport
failure. A crash event includes the last 64 KiB of stderr, decoded as lossy
UTF-8. Draining the stderr tail after signalling the group is also bounded by
the exit budget. Setup and exit-observer failures end supervision as `Failed`.

The default sliding window is five minutes. The first two crashes in the window
trigger restarts after 1 s and 2 s. The delay starts at the configured base,
doubles with the crash count in the window and is capped at 30 s. The third
crash in the default window persists `crashDisabled` for the launched version
and ends supervision. Explicit enable, disable or uninstall clears the marker.
A different version ignores the old marker, and a version change detected
at restart resets the supervisor's crash history. Before relaunching, the
supervisor checks that the plugin still exists, is enabled and has a `main`.

## Teardown

Stop requests attempt `shutdown` and `exit` within their separate budgets.
After those attempts, the supervisor still signals the process group and leader
with `SIGKILL` to clean up same-group descendants. Failure and crash paths also
tear down the group before reporting or restarting. An exit observer uses
`waitid(WNOWAIT)` to detect leader exit even if a descendant keeps a pipe
open. The leader stays unreaped while the group is signalled. The host closes
the Router, then reaps the leader or hands reaping to the child handle's
drop path, and removes the recorded group.

- A per-child guard owns the leader from spawn onward. Its drop kills the
  group and leader and arranges reaping if setup fails or the supervisor unwinds.
- `PluginHost::shutdown` signals all supervisors before waiting for them.
  Dropping the host synchronously signals every recorded group with `SIGKILL`
  and aborts the supervisors, even if the runtime has stopped polling.
- **Plugins must exit when stdin reaches EOF.** This contract covers host death
  without unwinding, such as when the host receives `SIGKILL`. A plugin that
  ignores EOF can survive that kind of host death.

The macOS `spawn_clean` path uses `POSIX_SPAWN_CLOEXEC_DEFAULT` and passes only
the three standard I/O descriptors. This applies where the spawn chdir action
is available. The fallback uses standard Unix process spawning. The process
boundary and capability checks govern host RPC access. Plugins still run with
the user's OS permissions. Descendants that leave the group with `setsid()` or
`setpgid()` can survive the group kill.
[Process spawner](../crates/fogbow-process/src/spawn.rs)

## Not in this version

- Settings UI, notification rendering, marketplace downloads, updates,
  activation events and applying declarative contributions in the editor are
  outside this core. Grant changes take effect at the next spawn.
- Whether enabled user plugins should run while an untrusted project is open
  remains a product decision. The current host has no project working
  directory or project-facing APIs.
- Exporting the exit observer from `fogbow-process` would let the host reuse
  it in place of its local `waitid` loop.
- An LSP server still launched through the unswept `fogbow-lsp` spawner can
  inherit a plugin pipe during its creation on macOS. Moving LSP launches to
  `spawn_clean` is a separate descriptor hygiene follow-up.

## Tests

Run `cargo test -p fogbow-plugins`. The Unix integration tests use a warmed
local fake plugin over stdio and check process and group cleanup.
[Plugin test fixture](../fixtures/plugins/README.md)
