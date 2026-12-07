#!/usr/bin/python3
"""Offline Claude stream-json peer for the Agent Chat scenes."""
import json
import os
from pathlib import Path
import sys

Path(sys.argv[0]).with_suffix(".pid").write_text(str(os.getpid()))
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
