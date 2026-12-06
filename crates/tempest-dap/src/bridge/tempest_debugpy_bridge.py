# SPDX-License-Identifier: MIT
"""Bridge one private Unix socket to a debugpy adapter's stdin/stdout."""

import contextlib
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time

MAX_HEADER = 16 * 1024
MAX_BODY = 256 * 1024 * 1024
STARTUP_LOG_LIMIT = 16 * 1024
DISCONNECT_SEQ = 2**31 - 1
ADAPTER_EXIT_WINDOW = 0.4
terminating = False


def frames(stream):
    while True:
        header = bytearray()
        length = None
        while True:
            line = stream.readline(MAX_HEADER + 1 - len(header))
            if not line and not header:
                return
            header.extend(line)
            if len(header) > MAX_HEADER or not line.endswith(b"\r\n"):
                raise ValueError("invalid DAP header")
            if line == b"\r\n":
                break
            name, _, value = line.partition(b":")
            if name.lower() == b"content-length":
                if length is not None or not value.strip().isdigit():
                    raise ValueError("invalid DAP content length")
                length = int(value)
        if length is None or length > MAX_BODY:
            raise ValueError("missing or oversized DAP content length")
        body = stream.read(length)
        if len(body) != length:
            raise ValueError("truncated DAP frame")
        yield header, body


def stop_adapter_session(session):
    # The adapter owns a private session. Its launcher and debuggee may
    # outlive it in separate process groups, including before DAP reports
    # a debuggee PID. Stop the leader first to prevent another launch.
    with contextlib.suppress(ProcessLookupError):
        if os.getsid(session) == session:
            os.kill(session, signal.SIGKILL)
    deadline = time.monotonic() + ADAPTER_EXIT_WINDOW
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            snapshot = subprocess.run(
                ["/bin/ps", "-axo", "pid="], stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, timeout=remaining, check=True,
            )
        except (subprocess.TimeoutExpired, subprocess.CalledProcessError):
            return
        found = False
        for pid in map(int, snapshot.stdout.split()):
            if pid == session:
                continue
            with contextlib.suppress(ProcessLookupError, PermissionError):
                if os.getsid(pid) == session:
                    os.kill(pid, signal.SIGKILL)
                    found = True
        if not found:
            return
        time.sleep(min(0.01, max(0, deadline - time.monotonic())))


def guard_debuggee():
    reader, writer = os.pipe()
    pid = os.fork()
    if pid:
        os.close(reader)
        # Escape the managed group before the adapter can launch a debuggee.
        os.setpgid(pid, pid)
        return pid, writer

    # A forced kill of the bridge closes the only writer. Keep this reader in a
    # separate group so it can still clean up the adapter's session.
    os.close(writer)
    for fd in (0, 1, 2):
        os.close(fd)
    try:
        with os.fdopen(reader, "rb") as reports:
            session = next(reports, None)
            debuggee = None
            graceful = False
            for report in reports:
                pid = int(report)
                if pid:
                    debuggee = pid
                else:
                    graceful = True
        if debuggee:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(debuggee, signal.SIGKILL)
        if session is not None and (debuggee is None or not graceful):
            stop_adapter_session(int(session))
    finally:
        os._exit(0)


def pump_client(client, stdin, write_lock, stopped):
    try:
        while not stopped.is_set() and (data := client.recv(65536)):
            with write_lock:
                stdin.write(data)
                stdin.flush()
    except (OSError, ValueError):
        pass
    finally:
        stopped.set()


def pump_adapter(stdout, client, adapter_session, report, stopped, disconnected):
    try:
        for header, body in frames(stdout):
            message = json.loads(body)
            if message.get("type") == "event" and message.get("event") == "process":
                pid = message.get("body", {}).get("systemProcessId")
                if type(pid) is int and pid > 1:
                    try:
                        if pid == os.getpgid(pid) and os.getsid(pid) == adapter_session:
                            report(pid)
                    except ProcessLookupError:
                        pass
            if message.get("type") == "response" and message.get("request_seq") == DISCONNECT_SEQ:
                disconnected.set()
                continue
            if not stopped.is_set():
                try:
                    client.sendall(header)
                    client.sendall(body)
                except OSError:
                    stopped.set()
    except (OSError, ValueError) as error:
        if not stopped.is_set() and not isinstance(error, BrokenPipeError):
            print(error, file=sys.stderr, flush=True)
    finally:
        stopped.set()
        disconnected.set()


def request_disconnect(stdin, write_lock):
    body = json.dumps({
        "seq": DISCONNECT_SEQ,
        "type": "request",
        "command": "disconnect",
        "arguments": {"terminateDebuggee": True},
    }).encode("ascii")
    with write_lock, contextlib.suppress(OSError, ValueError):
        stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
        stdin.flush()


def log_stderr(stderr, log):
    remaining = STARTUP_LOG_LIMIT
    while data := stderr.read1(4096):
        if remaining:
            size = min(remaining, len(data))
            log.write(data[:size])
            remaining -= size
        os.write(2, data)


def start_thread(target, *args):
    thread = threading.Thread(target=target, args=args, daemon=True)
    thread.start()
    return thread


def serve(listener, interpreter, stopped):
    guard_pid, guard_fd = guard_debuggee()
    lock = threading.Lock()
    write_lock = threading.Lock()
    disconnected = threading.Event()

    def report(pid):
        with lock:
            if guard_fd is not None:
                os.write(guard_fd, f"{pid}\n".encode("ascii"))

    adapter = None
    client = None
    stderr = None
    try:
        listener.settimeout(0.1)
        print("Debug server listening at " + listener.getsockname(), flush=True)
        while not stopped.is_set() and not terminating:
            try:
                client, _ = listener.accept()
                break
            except socket.timeout:
                continue
        if client is None or stopped.is_set() or terminating:
            return
        adapter = subprocess.Popen(
            [interpreter, "-I", "-m", "debugpy.adapter"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        report(adapter.pid)
        with open("adapter-startup.log", "wb", buffering=0) as log:
            stderr = start_thread(log_stderr, adapter.stderr, log)
            start_thread(pump_client, client, adapter.stdin, write_lock, stopped)
            start_thread(
                pump_adapter, adapter.stdout, client, adapter.pid, report, stopped, disconnected,
            )
            while not terminating and not stopped.wait(timeout=0.05):
                pass
            stopped.set()
            with contextlib.suppress(OSError):
                client.shutdown(socket.SHUT_RDWR)
            # Before configurationDone, debugpy has already launched its
            # debuggee but has not forwarded the process event to the client.
            if not disconnected.is_set():
                start_thread(request_disconnect, adapter.stdin, write_lock)
                disconnected.wait(timeout=0.6)
            adapter_deadline = time.monotonic() + ADAPTER_EXIT_WINDOW
            with lock:
                os.write(guard_fd, b"0\n")
                os.close(guard_fd)
                guard_fd = None
            # Keep the adapter PID reserved during the sweep. Reap it using
            # the remainder of the existing exit window.
            os.waitpid(guard_pid, 0)
            guard_pid = None
            try:
                adapter.wait(timeout=max(0, adapter_deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                adapter.kill()
                adapter.wait()
            stderr.join(timeout=0.2)
    finally:
        if guard_fd is not None:
            os.close(guard_fd)
        if guard_pid is not None:
            os.waitpid(guard_pid, 0)
        if adapter is not None and adapter.poll() is None:
            adapter.kill()
            adapter.wait()
        if client is not None:
            client.close()


def request_stop(*_):
    global terminating
    terminating = True


def main():
    signal.signal(signal.SIGTERM, request_stop)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
        listener.bind(sys.argv[1])
        listener.listen(1)
        serve(listener, sys.argv[2], threading.Event())


if __name__ == "__main__":
    main()
