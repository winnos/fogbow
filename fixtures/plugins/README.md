# Plugin test fixture

The Unix integration tests launch `fake_plugin.py` through a warmed shell
dispatcher. The dispatcher uses `/usr/bin/python3` and the script requires
Python 3.9 or later with only the standard library. On macOS the executable is
an Xcode Command Line Tools shim. Without those tools it can open an install
dialog and the fixture fails to launch.

The dispatcher passes the installed fixture directory to the script. The
fixture reads `scenario.json` and exchanges Content-Length framed JSON-RPC over
stdin and stdout. All scenario keys are optional.

| Key | Values and behavior |
| --- | --- |
| `handshake` | `ok` (default), `wrong_version`, `malformed`, `never`, `exit`, or `disconnect`. A disconnect closes stdout and delays reading stdin again for 10 seconds. |
| `on_execute` | `reply` (default), `hang`, `hang_once`, or `crash`. Hanging records the request ID and leaves it unanswered while the fixture continues to read stdin. |
| `call_after_initialized` | Object with `method` and `params`. The fixture waits for the call response before serving other requests. Command replies contain `{"call":{"result":…}}`, `{"call":{"error":…}}`, or `{"call":"pending"}` when no call was configured. |
| `spawn_descendant` | Starts a same-group `sleep 600` before the handshake so tests can verify process-group teardown. The supervisor or test guard cleans it up. |
| `descendant_inherits_stdio` | With `spawn_descendant`, the descendant inherits the fixture's stdout and stderr, so both pipes stay open after the leader exits. |
| `ignore_shutdown` | Ignores `shutdown`, `exit`, and SIGTERM. Stdin EOF still ends the fixture. |
| `crash_first` | Number of launches that exit with status 1 on receipt of `initialized`. Intentional crashes write a diagnostic to stderr. |
| `stderr_file` | Relative path to a file whose raw bytes are written to stderr before a `crash_first` crash. |

The fixture writes the launch count to `launches` and the last initialize
params to `initialize.json`. It flushes every `leader <pid> <pgid>` and
`child <pid>` line in `pids` before continuing. The `notifications` file
contains one JSON object with `method` and `params` per received notification.
The `commands` file records the `id` and `params` of every `command/execute`
request, including those left unanswered.
