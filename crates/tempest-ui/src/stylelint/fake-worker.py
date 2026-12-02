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
    while (root / "hold-stylelint").exists():
        time.sleep(0.01)

    diagnostics = []
    for line, content in enumerate(request["text"].splitlines()):
        if "!important" in content:
            column = len(content.split("!important", 1)[0].encode("utf-16-le")) // 2
            diagnostics.append(dict(severity="warning", message="Unexpected !important",
                                    rule="declaration-no-important", start=dict(line=line, column=column),
                                    end=dict(line=line, column=column + len("!important"))))
    print(json.dumps(dict(id=request["id"], diagnostics=diagnostics)), flush=True)
