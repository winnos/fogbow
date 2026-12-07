#!/usr/bin/python3
"""Run a scripted offline ACP peer over JSON-RPC lines."""

import json
import os
import pathlib
import signal
import sys
import time


_, script_flag, script, log_flag, log, *argv = sys.argv
assert (script_flag, log_flag) == ("--script", "--log")
log = pathlib.Path(log)
scenario = json.loads(pathlib.Path(script).read_text().replace("{ROOT}", os.getcwd()))
if isinstance(scenario, dict):
    scenario = scenario["restart" if log.exists() else "start"]
with log.open("a", buffering=1) as events:
    print(json.dumps({"argv": argv, "cwd": os.getcwd(), "pid": os.getpid()}), file=events)
    for step in scenario:
        if "send" in step:
            print(json.dumps(dict(step["send"], jsonrpc="2.0")), flush=True)
        elif "expect" in step:
            line = sys.stdin.readline()
            if not line:
                sys.exit(3)
            received = json.loads(line)
            print(json.dumps({"received": received}), file=events)
            if received != dict(step["expect"], jsonrpc="2.0"):
                sys.exit(3)
        elif "hold" in step:
            for line in sys.stdin:
                print(json.dumps({"received": json.loads(line)}), file=events)
        elif "ignore_term" in step:
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        elif "write" in step:
            spec = step["write"]
            pathlib.Path(spec["path"]).write_text(spec["text"])
        elif "wait_for_file" in step:
            while not pathlib.Path(step["wait_for_file"]).exists():
                time.sleep(0.01)
        elif "raw" in step:
            sys.stdout.write(step["raw"])
            sys.stdout.flush()
        elif "stderr" in step:
            sys.stderr.write(step["stderr"])
            sys.stderr.flush()
        elif "exit" in step:
            sys.exit(step["exit"])
        else:
            raise ValueError("Unknown fake-agent step")
