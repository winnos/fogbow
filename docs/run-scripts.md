# Running project tools

## Bottom dock

Terminal, Run, npm Scripts and Services share the bottom dock. Open a tool from
the tool-window stripe or the View menu. The default shortcuts are ⌥F12 for
Terminal, ⌘4 for Run and ⌘8 for Services. Press the shortcut for an already
visible tool to focus it. Press it again while that tool has focus to hide the
dock. ⇧Esc or the dock’s minus button hides any tool. If the dock had focus,
focus returns to the editor. In Run, npm Scripts and Services, Esc returns
focus to the editor and leaves the dock open.

Drag the dock’s top edge to change its height. When you switch projects in the
same window, Tempest restores the dock’s visibility, selected tool and height.
The layout is kept in memory for the app session.

### Terminal

Open Terminal to start an interactive login shell in the project root. Use
**New session**, the plus button or ⌘T with Terminal focused to add a session.
Each session has its own tab, ANSI output, selection and up to 10,000 lines of
scrollback. Use the mouse to select or scroll, and ⌘C, ⌘V and ⌘A to copy, paste
and select all. ⌘K clears the terminal and ⌘W closes the selected session.
With Gõ Nhanh or Telex, marked text appears at the cursor. Enter with marked
text commits the composition. Press Enter again to send the newline. Esc clears
an active mark if the input method passes the key through. Without a mark,
Esc goes to the shell. See the [terminal and dock bindings](settings.md#terminal-and-dock-bindings).

In an untrusted folder, the shell starts only when you explicitly open Terminal
or start a session. Restoring a visible Terminal after a project switch shows
**New session** without starting a shell. When you explicitly start a shell, it
runs your own startup files in that folder before you can read the **Untrusted
folder · shell only** notice. Startup files and prompt hooks can execute
project configuration. [Terminal process and trust](process-and-pty.md#terminal-sessions)

### npm Scripts and Run

**npm Scripts** lists `package.json` scripts by package, including supported
workspace members. Use **Refresh** to reread the manifests. Select a script and
press Enter, double-click its row or use its play button to open it in **Run**.
Script discovery works in untrusted folders. The run controls are disabled there
and show **Trust this folder to run project tools**. Run configurations also
require folder trust to execute.

Run streams stdout and stderr into a read-only ANSI console, with up to 10,000
lines of scrollback. Its header shows elapsed time while running and the exit
code or signal when finished. Each saved configuration name has one Run tab.
An unsaved script is identified by its package directory and script name.
Use **Stop** (⌘F2) or **Rerun** (⌘R) on the active result. Rerun waits for the
previous instance to exit, then clears and reuses the tab.

Tempest sets `FORCE_COLOR=1` for Run processes. On the first run of the app
session, it asks your interactive login shell for `PATH` from your home
directory with `TEMPEST_RESOLVING_ENVIRONMENT=1`. If the lookup fails or exceeds
its five-second deadline, Run shows a notice and uses the `PATH` Tempest
inherited at launch. The result is reused across runs and project switches.

### Create and run configurations

Open **Edit Configurations…** from the Run menu, command palette or toolbar
selector to create, edit or delete a Script or Command configuration. The
selector shows **Add Configuration…** when there are no entries. **OK**
saves and closes the dialog. **Apply** saves and keeps it open. **Cancel** closes
the dialog and preserves the last saved file. Use ⌃⌥R or click the toolbar
selector, then click ▶ or press ⇧F10 to run the selected configuration.

Running a script from npm Scripts selects its matching saved configuration if
there is one. Otherwise it selects a temporary configuration. Tempest keeps up
to five temporary entries in memory. **Save Configuration** in the toolbar
selector persists the selected temporary entry and keeps its existing Run tab.

### Angular CLI targets

The Run selector reads `angular.json` in the project and its npm workspace
packages. It lists each named target once, for example `ng: app:serve`. Pick a
target to select a temporary configuration, then use **Save Configuration**
to keep it. Picking a target can evict the oldest of the five temporary
configurations.

Tempest runs `node_modules/.bin/ng run <project>:<target>` in the directory
with `angular.json`. It can also use the CLI hoisted to the project root. When
the local CLI is missing, the selection shows `npm i -D @angular/cli` and
Run stays disabled. To pass a specific Angular configuration, add a Command
configuration with the corresponding `--configuration` option.

### Services and dev servers

**Services** lists the runs from the Run console under **npm scripts** and
**Commands**, including finished runs whose tabs are still open. Select a row
to see its status, any detected URL and its Run output. Use the row controls to
stop or rerun it, or open its detected URL. Interactive terminal sessions are
managed in Terminal.

Start Vite or webpack-dev-server through a script or command configuration.
Tempest inspects stdout and stderr separately and keeps the first complete
matching URL for each run. It accepts `http://` or `https://` with an exact host
of `localhost`, `127.0.0.1`, `[::1]` or `0.0.0.0`, an optional numeric port and a
maximum length of 2,048 bytes. The Run header and Services row show the printed
URL. **Open in Browser** revalidates the URL and opens a `0.0.0.0` address as
`localhost`. Rerun clears the previous URL.

**Debug in Browser** starts a Chrome debug launch for that local URL. The same action is available from the command palette while the dev server
is selected. Source-map breakpoints work in the editor as described in
[Browser debugging](debugger.md#browser-debugging).

### Closing runs and sessions

Hiding the dock leaves processes running. Closing a Terminal session or Run
tab requests termination of that session or run. Switching projects, closing
the workbench window or quitting tears down its Terminal sessions and Run
processes. On switch and quit, Tempest waits for tracked exits with bounded
three-second waits. The Run process group receives SIGTERM. Terminal teardown
sends SIGHUP to the shell group and its current foreground group. Both paths
escalate to SIGKILL if needed. [Process runner and PTY teardown](process-and-pty.md)

After a crash or a forced kill of Tempest, a Run process can be orphaned. A
surviving dev server can keep its port occupied. Interactive jobs started with
`nohup … &` or detached with `disown` can run in separate background process
groups and survive closing the terminal tab.

## Configuration file

Tempest loads `.tempest/run.json` from the project root, including in an
untrusted folder. The file is UTF-8 JSON with comments accepted on read and a
1 MiB size limit. It contains a `configurations` array of named entries. Names
must be unique and nonblank, without control characters or bidirectional
embedding, override and isolate characters. A missing file gives an empty
list. Syntax and schema errors report a position and leave the file untouched
until you save.

```json
{
  "configurations": [
    { "name": "Web dev server", "type": "script", "package": "packages/web", "script": "dev" },
    { "name": "Node version", "type": "command", "command": "node --version", "cwd": "." }
  ]
}
```

For `type: "script"`, `package` is the package directory and `script` is the
declared name in its `package.json`. For `type: "command"`, `command` is the
shell line passed to `/bin/sh -c` and `cwd` is its initial working directory.
Both `package` and `cwd` are relative to the project root. Use `.` for the root.
Absolute paths and `..` segments are rejected. Tempest also checks that the
resolved run directory stays inside the project before launching.

Each save atomically rewrites the entire file as plain JSON. Comments and
hand-written formatting are lost. [Configuration file implementation](../crates/tempest-run/src/config.rs)

### JavaScript Debug

Add a **JavaScript Debug** configuration in **Run Configurations**. Choose the
browser, then **Launch** with a URL or **Attach** to a running browser's DevTools
port. Use **Before launch** to select an existing script or command configuration.
Tempest reuses a running instance with a discovered local URL or starts the
configuration and waits up to 60 seconds for its first URL. A configured URL can
override the discovered URL. Stop Debugging cancels a pending launch.

This example runs the saved `dev` configuration before launching Chrome.

```json
{
  "name": "Debug checkout",
  "type": "javascript-debug",
  "browser": "chrome",
  "request": "launch",
  "webRoot": ".",
  "beforeLaunch": "dev"
}
```

Use `"edge"` for Microsoft Edge and `"attach"` for attach mode. `url`, `port`,
`webRoot` and `beforeLaunch` are optional. `port` defaults to `9222` and
`webRoot` defaults to the project root. A launch needs a URL from the
configuration or the dev server.

## Script core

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

The nearest declaration or lockfile wins. If the walk finds neither,
`.yarnrc.yml` or `.pnp.cjs` selects Yarn Berry. Without a match, Tempest uses npm.

A Yarn declaration with major version 2 or later selects Berry. Version 1
and unversioned declarations select Classic. For `yarn.lock`, Tempest checks
the lockfile's directory for `.yarnrc.yml`, `.pnp.cjs` or `.pnp.loader.mjs`, then
checks the first 1 KiB of the lockfile for a `__metadata:` header. Any of these
signals selects Berry. The Yarn v1 header, an empty lockfile and an
unrecognized header select Classic.

Both Yarn flavors use `yarn run <script>`. Tempest passes the script name as
a single argument and rejects empty names and names that start with a dash.
The npm Scripts package headers and the Run Configurations Package picker
show the detected manager. The Script field shows the command for the chosen
script. [Selection implementation](../crates/tempest-run/src/manager.rs)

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

## Debugging a configuration

Select a Command configuration such as `node src/app.js --sample "two words"`
and click Debug or press ⇧F9. Use a trusted project with vscode-js-debug installed.
[Installing js-debug](debugger.md#installing-js-debug)
Tempest resolves the program relative to the configuration's working directory,
then passes the arguments directly to Node. The command can contain quoted
arguments. Use literal values and omit shell metacharacters, environment
assignments and Node flags before the program. The Debug button explains why
an unsupported configuration is disabled.

For a Script configuration, Debug launches the selected package manager from
the package directory and attaches to child Node processes. The launch uses
the same package-manager selection as Run.

Save your files before debugging so breakpoint line numbers in the editor match
the files Node executes. Switching projects, closing the workbench window or
quitting requests that the debugging session disconnect.

## Python configurations

Add a configuration to `.tempest/run.json`, then select it in the project
Run selector. This example runs the `app` module in a project with a
`src/app` layout.

```json
{
  "configurations": [
    {
      "name": "App",
      "type": "python",
      "module": "app",
      "args": ["--label", "two words"],
      "cwd": "src",
      "launcher": "interpreter"
    }
  ]
}
```

Use exactly one of `module` and `script`. A module name consists of dotted
Python identifiers. A script such as `src/app/main.py` and the working
directory are both relative to the project root. Use `"."` for the project
root and `[]` for no arguments. Each argument
is passed directly to the process.

The `interpreter` launcher follows the current Python Interpreter selection.
The `uv` launcher finds `uv` on PATH and uses `uv run SCRIPT` or
`uv run -m MODULE`. uv may sync the environment as part of the run.
A run requires a trusted folder and streams output to the Run window.

In **Run Configurations**, choose the **Python** type and select **Script**
or **Module** as the entry point. Enter the script path or module, the
working directory, and optional arguments. Quotes group words into one
argument. Tempest passes the arguments directly to the selected launcher.
Choose **Interpreter** to use the active Python interpreter, or **uv** to
use the project's uv workflow.

## Cargo

In a trusted project, the Run selector shows Cargo rows after saved,
temporary and Angular configurations. Tempest looks for `Cargo.toml` at the
project root and for the nearest manifest to an open Rust file. It lists
`cargo run`, `cargo build`, `cargo test` and `cargo check` in each discovered
workspace, followed by its binary and example targets. Choose a discovered
row to run it as a temporary Command configuration. Use **Save Configuration**
to keep it.

Discovery runs `cargo metadata --format-version 1 --no-deps --offline` with
a 10-second timeout and a 32 MiB stdout limit. Tempest asks rustup to skip
automatic toolchain installs during discovery. Rustup versions older than
1.28 can ignore this request and download a pinned toolchain. Power Save
defers background discovery until
you open the Run selector or leave Power Save.

**Settings → Languages → Rust → Cargo features** applies the same feature set
to all discovered commands. Enter feature names separated by spaces or commas,
or enter `all` to pass `--all-features`.

The run gutter shows ▶ next to a top-level `fn main` in a Cargo binary or
example source file. Click it and choose **Run '<target>'** to run the
matching configuration. While Cargo metadata is unavailable, conventional
binary and example paths still show the marker. Running a target requires
folder trust and its Cargo metadata.
