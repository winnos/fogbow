"""Offline DAP fixture with the pinned adapter's startup and group shape."""

import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

root = Path(sys.argv[1])
mode = sys.argv[2]
if mode == "missing":
    sys.exit("ModuleNotFoundError: No module named 'debugpy'")

assert stat.S_IMODE(os.stat(".").st_mode) == 0o700
assert not Path("json.py").exists()
(root / "adapter").write_text(str(os.getpid()))
if mode == "hang":
    time.sleep(60)

seq = 0


def send(**message):
    global seq
    seq += 1
    body = json.dumps(dict(seq=seq, **message)).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    sys.stdout.buffer.flush()


def response(request, **body):
    send(type="response", request_seq=request["seq"], command=request["command"],
         success=True, body=body)


def start_debuggee():
    process = subprocess.Popen(
        [sys.executable, "-I", "-c",
         "import os,time; os.setpgrp(); print('ready', flush=True); time.sleep(60)"],
        stdout=subprocess.PIPE,
    )
    assert process.stdout.readline() == b"ready\n"
    assert os.getpgid(process.pid) == process.pid
    (root / "debuggee").write_text(str(process.pid))
    return process


launch = None
debuggee = None
try:
    while line := sys.stdin.buffer.readline():
        length = int(line.split(b":", 1)[1])
        assert sys.stdin.buffer.readline() == b"\r\n"
        message = json.loads(sys.stdin.buffer.read(length))
        command = message["command"]
        if command == "initialize":
            assert message["arguments"]["adapterID"] == "debugpy"
            response(message, supportsConfigurationDoneRequest=True)
        elif command == "launch":
            assert launch is None
            launch = message
            (root / "launch.json").write_text(json.dumps(message["arguments"]))
            if mode in ("early", "withhold-process"):
                debuggee = start_debuggee()
            send(type="event", event="initialized")
            if mode == "early":
                (root / "initialized").touch()
        elif command == "setBreakpoints":
            assert launch is not None
            response(message, breakpoints=[dict(verified=True)])
        elif command == "setExceptionBreakpoints":
            assert launch is not None
            response(message)
        elif command == "configurationDone":
            assert launch is not None and mode != "early"
            if mode != "withhold-process":
                debuggee = start_debuggee()
                send(type="event", event="process", body=dict(systemProcessId=debuggee.pid))
            response(message)
            response(launch)
            send(type="event", event="output",
                 body=dict(category="stdout", output=f"debuggee {debuggee.pid}"))
        elif command == "disconnect":
            assert message["arguments"] == {"terminateDebuggee": True}
            if mode in ("early", "slow-disconnect"):
                time.sleep(0.2)
            (root / "disconnect").touch()
            if mode == "early":
                assert debuggee is not None
                os.killpg(debuggee.pid, 9)
                debuggee.wait()
            response(message)
            if message["seq"] == 2**31 - 1:
                break
        else:
            raise AssertionError(command)
finally:
    if debuggee is not None:
        # Deliberately leave the separate group alive unless the bridge kills it.
        try:
            debuggee.wait(timeout=0.5)
        except subprocess.TimeoutExpired:
            pass
