"""A fake plugin that sends a burst of notification requests."""

import json
import os
from pathlib import Path
import runpy
import sys


root = Path(sys.argv[1])
fake = runpy.run_path(sys.argv[2])
send = fake["send"]
receive = fake["receive"]
fake["append_line"](root / "pids", f"leader {os.getpid()} {os.getpgrp()}")
scenario = json.loads((root / "scenario.json").read_text(encoding="utf-8"))


def notify(index):
    call_id = f"notification-{index}"
    send(
        id=call_id,
        method="host/showNotification",
        params={"level": "info", "message": str(index)},
    )
    response = receive(root)
    assert response["id"] == call_id
    return response.get("error")


while (message := receive(root)) is not None:
    method = message.get("method")
    if method == "initialize":
        send(id=message["id"], result={"protocolVersion": 1})
    elif method == "command/execute":
        errors = [notify(index) for index in range(scenario["burst"])]
        send(id=message["id"], result=errors)
    elif method == "shutdown":
        send(id=message["id"], result=None)
    elif method == "exit":
        break
