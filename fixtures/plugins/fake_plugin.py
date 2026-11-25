"""Scriptable JSON-RPC peer for tempest-plugins integration tests."""

import collections
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def read_message():
    stream = sys.stdin.buffer
    headers = {}
    while True:
        line = stream.readline()
        if not line:
            return None
        if line == b"\r\n":
            break
        name, value = line.split(b":", 1)
        headers[name.lower()] = value.strip()
    length = int(headers[b"content-length"])
    body = stream.read(length)
    return json.loads(body) if len(body) == length else None


def send(**fields):
    body = json.dumps({"jsonrpc": "2.0", **fields}).encode("utf-8")
    stream = sys.stdout.buffer
    stream.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    stream.write(body)
    stream.flush()


def append_line(path, line):
    with path.open("a", encoding="utf-8") as log:
        log.write(line + "\n")
        log.flush()


def receive(root):
    message = read_message()
    if message is not None and "method" in message and "id" not in message:
        append_line(root / "notifications", json.dumps({
            "method": message["method"],
            "params": message.get("params"),
        }))
    return message


def crash(reason):
    print(f"fake plugin: {reason}", file=sys.stderr, flush=True)
    sys.exit(1)


def serve(root):
    append_line(root / "pids", f"leader {os.getpid()} {os.getpgrp()}")
    scenario = json.loads((root / "scenario.json").read_text(encoding="utf-8"))
    handshake = scenario.get("handshake", "ok")
    on_execute = scenario.get("on_execute", "reply")
    ignore_shutdown = scenario.get("ignore_shutdown", False)
    if ignore_shutdown:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)

    launches = root / "launches"
    try:
        count = int(launches.read_text(encoding="utf-8")) + 1
    except FileNotFoundError:
        count = 1
    launches.write_text(f"{count}\n", encoding="utf-8")

    if scenario.get("spawn_descendant", False):
        # Inheriting stdout and stderr keeps the plugin's pipes open after the leader exits.
        output = None if scenario.get("descendant_inherits_stdio", False) else subprocess.DEVNULL
        descendant = subprocess.Popen(
            ["/bin/sleep", "600"],
            stdin=subprocess.DEVNULL,
            stdout=output,
            stderr=output,
        )
        append_line(root / "pids", f"child {descendant.pid}")

    call = "pending"
    hung_requests = []
    queued = collections.deque()
    while True:
        message = queued.popleft() if queued else receive(root)
        if message is None:
            return
        method = message.get("method")
        if method == "initialize":
            (root / "initialize.json").write_text(
                json.dumps(message.get("params")), encoding="utf-8"
            )
            if handshake == "exit":
                crash("exit during initialize")
            if handshake == "disconnect":
                os.close(sys.stdout.fileno())
                # Model a peer whose transport closes while its leader stays alive.
                time.sleep(10)
                continue
            if handshake != "never":
                version = {"wrong_version": 2, "malformed": "invalid"}.get(handshake, 1)
                send(id=message["id"], result={"protocolVersion": version})
        elif method == "initialized":
            if count <= scenario.get("crash_first", 0):
                if "stderr_file" in scenario:
                    sys.stderr.buffer.write((root / scenario["stderr_file"]).read_bytes())
                    sys.stderr.buffer.flush()
                crash(f"crash after initialized on launch {count}")
            request = scenario.get("call_after_initialized")
            if request is not None:
                call_id = "fake-host-call"
                send(id=call_id, method=request["method"], params=request["params"])
                while True:
                    response = receive(root)
                    if response is None:
                        return
                    if "method" not in response and response.get("id") == call_id:
                        call = (
                            {"error": response["error"]} if "error" in response
                            else {"result": response["result"]}
                        )
                        break
                    queued.append(response)
        elif method == "command/execute":
            append_line(root / "commands", json.dumps({
                "id": message["id"],
                "params": message.get("params"),
            }))
            if on_execute == "crash":
                crash("crash during command/execute")
            if on_execute == "hang" or (on_execute == "hang_once" and not hung_requests):
                hung_requests.append(message["id"])
            else:
                send(id=message["id"], result={"call": call})
        elif method == "shutdown" and not ignore_shutdown:
            send(id=message["id"], result=None)
        elif method == "exit" and not ignore_shutdown:
            return


if __name__ == "__main__":
    serve(Path(sys.argv[1]))
