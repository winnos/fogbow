#!/usr/bin/python3
"""Replay an offline stream-json scenario through stdio."""

import json
import os
import pathlib
import sys


def contains(actual, expected):
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(
            key in actual and contains(actual[key], value)
            for key, value in expected.items()
        )
    return actual == expected


_, script_flag, script, log_flag, log, *argv = sys.argv
assert (script_flag, log_flag) == ("--script", "--log")
scenario = pathlib.Path(script).read_text().replace("{ROOT}", os.getcwd())
with pathlib.Path(log).open("a", buffering=1) as events:
    print(json.dumps({"argv": argv, "cwd": os.getcwd()}), file=events)
    for step in json.loads(scenario):
        if "send" in step:
            print(json.dumps(step["send"]), flush=True)
        elif "expect" in step:
            line = sys.stdin.readline()
            if not line:
                sys.exit(3)
            received = json.loads(line)
            print(json.dumps({"received": received}), file=events)
            if not contains(received, step["expect"]):
                sys.exit(3)
        elif "hold" in step:
            for line in sys.stdin:
                print(json.dumps({"received": json.loads(line)}), file=events)
        elif "exit" in step:
            sys.exit(step["exit"])
        else:
            raise ValueError("Unknown fake-agent step")
