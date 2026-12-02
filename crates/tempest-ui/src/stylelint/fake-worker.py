import json
import os
from pathlib import Path
import sys
import time

root = Path.cwd()
with (root / "stylelint-pids").open("a") as log:
    print(os.getpid(), file=log)

for raw in sys.stdin:
    request = json.loads(raw)
    with (root / "stylelint-requests").open("a") as log:
        print(raw.rstrip(), file=log)
    while (root / "hold-stylelint").exists() or (root / f"hold-stylelint-{os.getpid()}").exists():
        time.sleep(0.01)

    text = request["text"]
    response = dict(id=request["id"], diagnostics=[])
    if request["mode"] == "fix":
        response["code"] = text.replace(" !important", "")
    else:
        offset = 0
        for line, content in enumerate(text.splitlines(keepends=True)):
            if "!important" in content:
                column = len(content.split("!important", 1)[0].encode("utf-16-le")) // 2
                end = column + len("!important")
                row = dict(severity="warning", message="Unexpected !important",
                           rule="declaration-no-important", start=dict(line=line, column=column),
                           end=dict(line=line, column=end))
                if request["mode"] == "inspect":
                    row["fix"] = dict(range=[offset + column - 1, offset + end], text="")
                response["diagnostics"].append(row)
            offset += len(content.encode("utf-16-le")) // 2
    print(json.dumps(response), flush=True)
