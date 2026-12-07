#!/usr/bin/python3
"""Offline Claude stream-json peer for the Agent Chat scenes."""
import json
import os
from pathlib import Path
import sys

_, script_flag, script, pid_flag, pid_file, *_ = sys.argv
assert (script_flag, pid_flag) == ("--script", "--log")
Path(pid_file).write_text(str(os.getpid()))
for line in sys.stdin:
    message = json.loads(line)
    if message.get("request", {}).get("subtype") == "initialize":
        print(json.dumps({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": message["request_id"],
                "response": {},
            },
        }), flush=True)
    elif message["type"] == "user":
        for record in Path(script).read_text().splitlines():
            event = json.loads(record)
            path = event.get("request", {}).get("input", {}).get("file_path")
            if path:
                event["request"]["input"]["file_path"] = path.replace("{ROOT}", os.getcwd())
            print(json.dumps(event), flush=True)
