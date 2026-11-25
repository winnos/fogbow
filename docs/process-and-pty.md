# Process runner and PTY core

The gpui-free `tempest-process` crate shares process execution across formatting,
Git and project scripts. `Spec` carries the executable, arguments, working
directory and changes to the inherited environment. `find_executable` resolves an
executable from a supplied PATH. The formatter keeps its own tool discovery.
[Public exports](../crates/tempest-process/src/lib.rs)

## Blocking commands

`collect` sends the supplied bytes to stdin and returns a `Collected` result
with the exit code, stdout and stderr. The caller supplies the deadline and
per-stream `Limits`. On Unix, `Termination::Immediate` sends SIGKILL to the
process group on failure. `Termination::Graceful` sends SIGTERM, waits two
seconds and then sends SIGKILL when the deadline or output limit stops a running
command. On normal exit, the runner cleans up the process group before reaping
the leader so descendants holding pipes cannot keep it waiting.
[Blocking runner](../crates/tempest-process/src/collect.rs)

## Streaming commands

On Unix, `spawn` starts a process group with stdin closed and returns
`Running`. Drain its bounded event queue regularly. `Event::Stdout` and
`Event::Stderr` preserve byte order within each stream. `Event::Exited` comes
after a bounded final drain of both streams, with an `ExitStatus` containing
the exit code or signal number from the OS wait result. A detached
descendant holding a pipe open cannot hold up the exit notification. The
runner cleans up the group when the leader exits.

`Killer::kill` and dropping `Running` request group termination with SIGTERM
and a background grace period of up to two seconds before SIGKILL. The grace
ends as soon as the leader exits, when the runner sends SIGKILL to the group
even if a descendant is still handling SIGTERM. Repeated requests after
termination starts or the child exits have no effect. [Streaming runner](../crates/tempest-process/src/stream.rs)

## Terminal sessions

`pty::spawn` is Unix-only. Supply a shell and working directory in `Spec`,
set TERM and PATH for the child, and provide the initial row and column
counts in `Size`. The child gets a controlling terminal with combined
stdin, stdout and stderr. Before exec, it starts with an empty signal mask
and default dispositions for SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM and
SIGALRM. The child closes inherited non-close-on-exec descriptors from 3 up
to the lower of the soft descriptor limit and 10,240, exclusive. Callers
that hold descriptors at or above that bound must mark them close-on-exec.
PTY setup sets `FD_CLOEXEC` immediately after `openpty` and `pipe`. A
concurrent spawn on another thread can inherit one of those descriptors
between creation and the flag being set.

`Session::write` queues up to 64 KiB per call without waiting for the child to
read it. It returns `WouldBlock` while the input queue is full.
`Session::resize` sets the terminal size. Drain `Session::events` regularly
to consume raw `Event::Output` bytes. A full output queue pauses PTY reads. VT parsing and rendering belong to the
caller. The reader treats a zero-length read or EIO as terminal EOF.
`Event::Exited` follows the final output drain and takes its status from
the OS wait result, so a background job holding the slave does not delay
natural exit notification.

`Session::handle` clones a `Send + Sync` control handle for writing, resizing
and killing while one thread owns and drains the session. Dropping a handle
leaves the shell running until its session is dropped or explicitly killed.

`Session::kill` and dropping `Session` send SIGHUP to the shell group and
the current foreground group when it differs. Input and resize return a
broken-pipe error once teardown starts. The I/O workers release the master
when they stop. A helper in the shell's session joins the foreground group
and holds its identity through the two-second grace period, including when a
pipeline's group leader has already exited. The helper escalates against its
own group, and the waiter reserves the shell group ID through its escalation.
Calling kill after exit has no effect. [PTY implementation](../crates/tempest-process/src/pty.rs)

The terminal core is trust-agnostic. In an untrusted folder, Tempest starts
a shell only on explicit open and shows an **Untrusted folder · shell only**
notice. The shell runs your own startup files in that folder before you can
read the notice. Startup files and prompt hooks can execute project
configuration. [Terminal in the bottom dock](run-scripts.md#terminal)
