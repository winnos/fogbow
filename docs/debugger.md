# Debugger core

`fogbow-dap` is a gpui-free Debug Adapter Protocol (DAP) client for launching
and attaching to Node.js programs through vscode-js-debug.
[Public exports](../crates/fogbow-dap/src/lib.rs)

## Debugger UI

### Breakpoints

Breakpoints follow lines as you edit. Deleting a whole line removes its
breakpoint. Undo restores the text and leaves its breakpoint removed. If you join
two lines and then undo the join, a breakpoint from the second line stays on the
first line.

| Kind | Gutter glyph | Behavior |
| --- | --- | --- |
| Line breakpoint | Circle | Pauses when execution reaches the line. |
| Conditional breakpoint | Circle with an equals mark | Pauses based on an expression, a hit count, or both. |
| Logpoint | Diamond | Writes its message when the breakpoint is hit and continues execution. A condition or hit count can limit when it logs. |

The fill shows whether the breakpoint is verified, unverified, or disabled.
Breakpoint options stay with their rows when the file closes and reopens.
Hover a breakpoint to read its adapter message, including whether the
adapter supports its options.

Right-click or Control-click a breakpoint disc, or run **Edit Breakpoint…**
with the caret on its line. The popover shows Enabled, Suspend, Condition,
Hit count and Log message. Turn off Suspend to enter a log message with
`{expr}` substitutions. Shift-click in the line-number gutter of a debuggable
file to add a logpoint and focus Log message. Shift-click on an existing
breakpoint opens it for editing. Option-click still toggles Enabled.

Tab and Shift-Tab move between controls. Enter activates the focused checkbox
or button, and pressing Enter on Remove deletes the breakpoint. Enter in a
text field, Escape and clicking outside apply the draft and close the popover.
With Suspend off and an empty Log message, the logpoint uses
`Breakpoint reached: <path>:<line>`. While composing marked text, Enter and Tab
commit the mark and Escape cancels the mark. The popover stays open.

## Locating js-debug

`locate` checks the explicit adapter directory first, then `FOGBOW_JS_DEBUG`,
then `<app-support>/js-debug`. Each candidate must contain
`src/dapDebugServer.js`. An invalid candidate falls through to the next one.

Fogbow never downloads the adapter. The lookup skips VS Code extension
directories because the `.vsix` lacks the standalone server. It also skips npm,
where the `js-debug` package is unrelated.

If all candidates fail, the error lists the checked server paths in lookup order.

```text
vscode-js-debug was not found (checked: <paths>). Extract js-debug-dap-v1.140.1.tar.gz from https://github.com/microsoft/vscode-js-debug/releases into the Fogbow app-support folder, or set FOGBOW_JS_DEBUG.
```

[Lookup implementation](../crates/fogbow-dap/src/locate.rs)

## Installing js-debug

Download `js-debug-dap-v1.140.1.tar.gz` and extract it so the adapter directory
is `~/Library/Application Support/Fogbow/js-debug`. The first Fogbow launch
imports your data from the former app even if you install the adapter first.
[vscode-js-debug v1.140.1 release](https://github.com/microsoft/vscode-js-debug/releases/tag/v1.140.1)

```sh
app_support="$HOME/Library/Application Support/Fogbow"
mkdir -p "$app_support"
tar -xzf js-debug-dap-v1.140.1.tar.gz -C "$app_support"
```

To use another location, set `FOGBOW_JS_DEBUG` to the extracted `js-debug`
directory. For development, `scripts/prepare-js-debug.sh` fetches the pinned
version, verifies the archive's SHA-256 before extracting it into the user cache
(`$XDG_CACHE_HOME` or `~/Library/Caches`), and prints the export command.
[Adapter preparation script](../scripts/prepare-js-debug.sh)

## Transport and sessions

On Unix, Fogbow starts `node dapDebugServer.js <socket>` through
`fogbow-process`. The socket lives in a private `0700` temporary directory.
Each session has its own connection. The root supervises the session tree,
and each accepted `startDebugging` request opens a child connection that
carries threads and stops. [Adapter startup](../crates/fogbow-dap/src/launch.rs)

`disconnect` requests termination for a launched debuggee and detaches from an
attached one. Dropping the session closes the connections and terminates the
adapter's process group. In a macOS check with js-debug v1.140.1, the running
`./loop.js` debuggee shared the adapter's process group and exited both when the
session was dropped and when the adapter received `SIGKILL`. The fixture's PID
disappeared immediately after the adapter exited. `pgrep -f fixtures/node-debuggee`
returned no matches even while the fixture ran because js-debug passed a relative
path. A `pgrep` check for `./loop.js` found the PID before shutdown and returned
no matches after it. [Session lifecycle](../crates/fogbow-dap/src/session.rs)

`SessionShutdown::disconnect` can detach while the session worker is waiting
for a DAP reply. The wait budget covers writing the disconnect request and
receiving its reply. Shutdown then closes the sockets and requests termination
of the adapter's process group. Attach callers pass `terminateDebuggee: false`.

## Launch and attach

`Session::launch` takes a `LaunchConfig` with the project root, launch target,
arguments, working directory, stop-on-entry flag, PATH and initial breakpoints.
`LaunchTarget::Program` runs a Node entry file. `LaunchTarget::Runtime` resolves
an executable on the supplied PATH and passes its runtime arguments. The program
and working directory must resolve inside the project. Both targets enable
js-debug child auto-attach.
`Session::attach` takes an `AttachConfig` with the project root, inspector host
and port, PATH and initial breakpoints. `DEFAULT_ATTACH_PORT` is `9229`.
`Session::attach_cancellable` polls a cancellation signal during adapter startup
and the DAP handshake until it sends the attach request.

Both calls take an already resolved adapter. They reload persisted project trust
before looking up any project paths or Node, again before spawning the adapter,
and again before opening each child connection. [Launch and attach implementation](../crates/fogbow-dap/src/launch.rs)

`SessionError` covers untrusted projects, missing Node or runtime executables, overlong socket paths,
invalid launch paths or adapter startup failures, readiness timeouts, process
errors, I/O errors and DAP request errors. After startup, `SessionEvent::Ended`
reports the end reason, including a rejected launch or attach and revoked trust.
[Session errors and events](../crates/fogbow-dap/src/session.rs)

Inspector discovery reads a local process snapshot. It lists the current user's
`node` processes and excludes js-debug adapters. The scan reads `NODE_OPTIONS`
before command-line options and stops parsing at the script or `--`. The
`--inspect`, `--inspect-brk`, and `--inspect-wait` flags enable discovery.
`--inspect-port` and `--debug-port` change the address. A port-only flag keeps
the configured host. A port of `0` requests a random port, so enter the actual
port when attaching. Wildcard addresses resolve to their loopback equivalents.
If two processes claim the same inspector port, the scan can list both because
it reads process options without probing sockets.
On macOS, `NODE_OPTIONS` is hidden for platform binaries. Node installed through nvm or Homebrew runs as a user executable.
[Inspector discovery implementation](../crates/fogbow-dap/src/inspect.rs)

## Breakpoints, stepping and inspection

`set_breakpoints` replaces the breakpoint list for a source on every live
session and stores it for future children. `SourceBreakpoint` supports line
breakpoints, conditions, hit counts and log messages. Each connection receives
only the breakpoint features it advertises. Unsupported entries keep their
place in the reply as unverified and show the first applicable message below.

- Debug adapter does not support logpoints
- Debug adapter does not support conditional breakpoints
- Debug adapter does not support breakpoint hit counts

An adapter can verify a previously unverified breakpoint by sending a
`BreakpointChanged` event once it resolves the breakpoint.

`LaunchConfig` and `AttachConfig` accept the initially selected exception
filter IDs. `Session::set_exception_filters` replaces that selection on every
live connection and stores it for future children. Each connection receives
the selected IDs that appear in its advertised exception filters. An empty
selection clears exception breakpoints.

`continue_`, `next`, `step_in`, `step_out`, `pause`, `threads`, `stack_trace`,
`scopes`, `variables`, `evaluate`, `evaluate_in` and `terminate` each return a `Pending`.
Call `Pending::wait(timeout)` for the result.

`evaluate` sends the DAP `repl` context. Use `evaluate_in` with
`EvaluateContext::Watch` for a watch expression or `EvaluateContext::Hover`
for a hover preview. These contexts let the adapter apply its evaluation
rules for each surface.

Use `completions` when the session advertises `supportsCompletionsRequest`.
It sends the full input and a one-based line and UTF-16 column. Use
`completion_range` to convert js-debug's absolute UTF-16 replacement offsets
to byte offsets in the input.
[Session requests](../crates/fogbow-dap/src/session.rs)

## State model

`DebugState::apply` folds events into plain data without I/O. A new stop, a
continue for the stopped thread or all threads, exit of the stopped thread,
child session end, or overall session end clears the affected frames, scopes
and variables.

Use `set_threads`, `set_frames`, `set_scopes`, `set_variables` and
`push_evaluation` to store request results. Frames, scopes and variables are
stored only for stopped sessions. Capture `SessionState::stop_generation`
when issuing an inspection request and pass it to the corresponding setter
with the response. Output and evaluation history are each capped at 10,000 entries per session,
discarding the oldest entries as new ones arrive.
Each output entry retains its DAP `variablesReference`, which can identify an
object even when the output has no text.
[State implementation](../crates/fogbow-dap/src/state.rs)

## Tests

The framing, protocol, lookup and state tests run without js-debug. On Unix,
the connection, session, transport and trust tests also run without it. The
real launch, pause and attach tests require Node on PATH and a standalone
adapter. Each prints a `skipped:` line with the reason if a prerequisite is
missing. The missing-adapter lookup test runs even without the adapter.

```sh
eval "$(scripts/prepare-js-debug.sh | tail -1)"
cargo test -p fogbow-dap --test dap real
```

[Real integration tests](../crates/fogbow-dap/tests/dap/real.rs)

## Out of scope

Browser discovery currently supports macOS. Windows support is outside this core.
[Public exports](../crates/fogbow-dap/src/lib.rs)

Rust debugging with lldb-dap or CodeLLDB needs a stdio or TCP transport in
`fogbow-dap`, launch before `configurationDone`, a native program launch
route and `runInTerminal` handling.

Click in the line-number gutter to add or remove a line breakpoint, or press
⌘F8 to toggle it at the primary caret. Option-click a breakpoint to disable
or re-enable it. A disabled breakpoint appears muted and stays on its line.
On changed lines, the right side of the number column opens the Git hunk.
Use the left side of the gutter or ⌘F8 to toggle a breakpoint there.

Breakpoints on folded lines reappear when you unfold the code. They stay in
memory when you close and reopen a file within the project. Reloading a file
keeps its existing breakpoint row numbers within the new file length.

### Session and toolbar

Starting a debug session opens the Debug tool window in the bottom dock.
Use the Debug stripe button or ⌘5 to toggle it. The Debugger tab shows the
stopped thread's frames and has controls for Resume, Pause, Step Over, Step
Into, Step Out and Restart, followed by Stop for launch sessions or Detach
for attach sessions. Restart relaunches the same launch configuration.
The Console tab displays session output and evaluates JavaScript expressions.

With a live session, use F8 to step over, F7 to step into, ⇧F8 to step out and
F9 to resume. These keys still reach a focused terminal. When the session
ends, F8 and ⇧F8 return to problem navigation and F7 returns to Git change
navigation.

### Paused line

A stop opens the source file, unfolds the line if needed and scrolls it into
view. A full-width band and a gutter arrow mark the paused line. Continuing
execution clears the marker.

Enabled breakpoints appear as outlines until a live adapter verifies them.
Verification can come from a child session. If the adapter resolves a
breakpoint to a different line, hover its gutter row to see the resolved line.
Fogbow resends enabled breakpoints for a source after row or option changes.
Unsaved changes can shift the editor rows away from the source lines the
running program uses on disk.

### Frames and variables

Each stop selects the top frame. Click another frame to inspect its scopes
and variables. When several threads are stopped or a child session is live,
use the Threads selector to switch between available paused threads.

Expand a scope or object to load its children. Fogbow reloads expanded paths
at the next stop and drops paths that have disappeared. Click a Variables row
to focus the tree. Use Up and Down to move between visible rows, Right to
expand or enter a branch, and Left to collapse or move to the parent.
Enter or Space toggles the selected branch.

### Watches

Click **Add watch** at the top of Variables, type an expression and press Enter.
Click **Edit** or press Enter on a selected watch to replace its expression.
Click **Remove** or press Delete on a selected watch to remove it. Expand an
object result with its chevron or Right to inspect its children.

Fogbow evaluates watches in the selected frame at every stop and when you
switch frames. Evaluation errors appear beside their expressions. The watch
list stays available between sessions while the workbench is open.

With text composition active in the watch editor, Enter commits the marked
text. Press Enter again to save the watch. Escape cancels the mark first.

### Evaluate

While paused, press ⌥F8 to open Evaluate Expression. Enter runs the expression
in the selected stack frame. Expand an object result by clicking its chevron.
The panel shows adapter errors beside the expression. You can keep the panel
open while clicking in the editor, setting breakpoints and stepping.

Use Up and Down to browse the last 50 distinct expressions and return to your
draft. The history lasts for the workbench run. Escape closes the panel, and
ending the debug session closes it automatically. During text composition,
Enter commits the mark and Escape cancels it.

### Quick evaluate and hover

Select an expression on one line and press ⌥⌘F8 while paused. Fogbow
evaluates the selection in the selected frame and opens a value card at the
selection. Expand an object result with its chevron.

With hover enabled, rest the pointer on an identifier in the selected frame's
source file to see its value. Hover follows plain member access such as
`config.server.port` and uses the adapter's Hover context. If evaluation fails,
Fogbow shows any available language documentation or diagnostic. Resuming
closes the value card.

### Debugging npm scripts

Select a Script configuration and click Debug or press ⇧F9. A breakpoint in
a child Node process can verify and pause independently of the package manager
process. Save changes before starting the debugger. Unsaved buffer lines can
differ from the source lines the debugger receives from the runtime.

### Debugging a test

Choose Debug from the gutter's test icon menu or select a result in the Tests
window and click Debug. Fogbow opens the Debug window and reveals the source
line when a breakpoint is hit. Jest runs in-band. Vitest attaches to the runner's
workers. A long pause may still reach Vitest's worker communication timeout.
Mocha and Playwright start the installed CLI through js-debug. See
[Test runner debugging](test-runner.md#debugging-a-test).

### Browser debugging

Create a **JavaScript Debug** configuration, then choose **Google Chrome** or
**Microsoft Edge**. Launch starts a browser at the URL in the configuration.
**Debug in Browser** next to a dev server's local URL starts a debug launch for
that URL. Set breakpoints in your original JavaScript or TypeScript source.
js-debug uses source maps to bind the breakpoints to the browser's scripts.

For launch, Fogbow checks `/Applications` first, then `~/Applications`.
For Chrome it tries Google Chrome, Chrome Canary and Chromium. For Edge it tries
Microsoft Edge, Edge Beta, Edge Dev and Edge Canary. A missing-browser error lists
the checked executable paths and offers the other browser. See
[Run configurations](run-scripts.md#javascript-debug).

Attach connects on loopback to the configured DevTools port, which defaults to
9222. Start the browser with `--remote-debugging-port=9222` and a separate
`--user-data-dir`. Stop Debugging disconnects from an attached browser and leaves
it open.

For launch, Fogbow owns a fresh profile per session. The standalone js-debug
launcher spawns Chromium detached from the adapter process group. On stop, project
switch or orderly app quit (including SIGTERM), Fogbow identifies the browser
by the profile's lock or command line, reaps its processes, and removes the
profile. A crash or SIGKILL can leave both the browser and its
`$TMPDIR/fogbow-browser-*` profile behind.

[scripts/test-browser-debug.sh](../scripts/test-browser-debug.sh) runs the opt-in
Chrome source-map and cleanup check. It needs the cached adapter, Chrome and Node.

### Inline values

While paused, Fogbow shows local values from the top stack frame on the lines of
its enclosing function through the paused line. It matches identifiers in the
source against the variables returned by js-debug for that frame. Values that
changed since the prior stop use a distinct color.

Stepping keeps the previous values visible for up to 250 ms while the new
frame's values arrive. Continue, switching sessions and ending the session clear
them. The editor hides the labels during marked-text composition. Turn them off
under **Settings → Debugger** or set `debugger.inlineValues` to `false`.

### Breakpoints tab

Open **Breakpoints** in the Debug tool window, press ⇧⌘F8, or choose **View
Breakpoints** from the command palette. The list is available between debug
sessions. Files are grouped by project-relative path, including files with
closed editor tabs. Each row shows its line number, enabled state and any
condition, hit count or log message. An unverified row shows the adapter's
message when available.

| Input | Result |
|---|---|
| ↑ / ↓ | Move the selection. |
| ← / → or click a chevron | Collapse or expand a group. |
| Space or click the checkbox | Disable or re-enable the breakpoint. |
| Delete / Backspace | Remove the selected breakpoint. |
| Enter / F4 / double-click | Jump to the selected line and open its file if needed. |

### Exception breakpoints

**Exception Breakpoints** appears above the file groups, including when the
list has no line breakpoints. Before the first session, the list offers
js-debug's **Caught Exceptions** and **Uncaught Exceptions**, both off. Use
Space on a selected filter or click its row to toggle it. Caught Exceptions
includes throws handled by the program. Uncaught Exceptions stops at throws
that escape handling.

The last non-empty list reported by an adapter supplies the labels and
descriptions. Fogbow keeps that list and the selected filter IDs in memory
between sessions. Changes apply to the running debugger, including child
sessions. Each adapter connection receives only the selected filters it
advertises, when it starts and when the selection changes.

### Console

Open **Console** in the Debug tool window to read program output. Click a
chevron to expand an object logged by the program. The console follows new
output when you are at the bottom and preserves the scroll position when you
scroll up. Long lines scroll horizontally, and lines over 10,000 characters
show how many characters were omitted. The console keeps up to 10,000 rows,
trimming the oldest output lines and removing old input, result or object
entries whole as needed. It clears when a new debug session starts.

Click the input below the output and press Enter to evaluate a JavaScript
expression. While paused, the expression uses the selected stack frame.
While running, it uses global scope. You can edit a draft while the paused
stack loads, and evaluation becomes available when the frame is ready.
Use Shift+Enter to add a line and submit the entire expression with Enter.
Output produced during evaluation is shown as it arrives, and the reply
appears as a value or an error.
Click a chevron to inspect an object result while its scope is available.

When the adapter supports completions, press Tab or Ctrl+Space to request
suggestions at the caret. Keep typing to narrow the list. Use ↑ and ↓ to
select a suggestion, Enter or Tab to insert it, and Escape to close the list.

During Vietnamese text composition, Enter, Shift+Enter and Tab commit the
marked text. Escape cancels the mark and keeps the field focused. Escape
returns focus to the editor when the input has no mark or open suggestions.

### Attach and detach

In a trusted project, choose **Attach to Node.js/Chrome…** from the command
palette to connect to a Node.js inspector. The picker takes a snapshot of your
local Node.js processes with inspector flags such as `--inspect` and
`--inspect-brk`. Each row shows the command and PID, plus the configured port
or a random-port hint. Scripts inside the project appear with project-relative
paths and sort first. Type part of a command, a PID or a port to filter. An
exact PID or port selects a matching attachable process. Select a row and
press Enter to attach.

Enter a port for IPv4 loopback or type a full address, such as
`192.168.1.10:9229` or `[::1]:9229`. With an empty query, Enter connects to
`127.0.0.1:9229`. For a random port (`--inspect=0`), use the address Node prints
in its terminal. The snapshot comes from process arguments and visible
`NODE_OPTIONS`. Reopen the picker to refresh it.

Fogbow never terminates a process it did not start. Stop detaches from an
attached process and leaves it running. Restart detaches and reconnects to
the same inspector address. Quitting Fogbow or switching or closing the
project also detaches and reaps the debug adapter. Stopping before the
adapter is ready cancels startup.

### Terminal auto-attach

When Node prints its inspector banner in Fogbow's integrated terminal,
choose **Attach Debugger** above the terminal grid to connect. The
**Attach to Node.js/Chrome…** picker also lists terminal offers immediately
after the typed-address row.

Terminal offers accept local loopback and wildcard addresses. Wildcard
addresses connect over loopback. For other addresses, enter the address
in the attach picker.

Dismiss an offer with ×. A fresh banner in that terminal brings it back.
An offer disappears when its terminal session exits or an attach to its
address fails. A foreground job's offer also clears when new output
arrives after the job gives up the foreground. Background inspector
offers stay visible while other commands run.

## Python adapter

Python debugging uses the selected interpreter and requires a trusted project.
The local adapter comes from that interpreter’s installed debugpy package.
Fogbow starts it with `-I -m debugpy.adapter` in a private temporary directory.
A staged helper relays DAP over a Unix socket in that directory.

The launch request supplies the script or module, argument list and project
working directory. It uses the Debug Console, enables Just My Code, and
disables automatic subprocess debugging. A separate-group debuggee is stopped
when the socket closes or the bridge is terminated, including forced shutdown.

The interpreter’s site-packages can be checked without starting Python. For
interpreters that need a runtime check, Fogbow can run an isolated, bounded
`find_spec` probe outside the project. The adapter’s own import error is
reported if it still fails to start.

Choose a saved Python configuration in the Run selector, then use **Debug**.
For **uv** configurations, Debug uses the project's `.venv/bin/python`.
When debugpy is missing, the interpreter menu shows the command and **Copy**.
Run remains available and uses the configuration's original launcher.
