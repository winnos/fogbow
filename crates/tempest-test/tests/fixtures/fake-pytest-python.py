#!/usr/bin/python3
import json
import os
from pathlib import Path
import signal
import subprocess
import sys


arguments = sys.argv[1:]
if arguments[:4] != ["-m", "pytest", "-p", "tempest_pytest_reporter"]:
    sys.exit("expected python -m pytest -p tempest_pytest_reporter")
Path("pytest-argv.json").write_text(json.dumps(sys.argv))

if Path("sleep-pytest").exists():
    child = subprocess.Popen(["/bin/sleep", "60"])

    def stop(_signal, _frame):
        raise SystemExit(143)

    signal.signal(signal.SIGTERM, stop)
    try:
        Path("test.leader").write_text(f"{os.getpid()}\n")
        Path("test.child").write_text(f"{child.pid}\n")
        child.wait()
    except SystemExit:
        child.wait()
        raise
    sys.exit(0)

file = str(Path("tests/test_models.py").resolve())
source = Path(file).read_text().splitlines()
cases = [
    (["test_baseline"], "passed"),
    (["TestModel", "test_default_steps"], "passed"),
    (["TestModel", "test_scale", "[1-2]"], "passed"),
    (["TestModel", "test_scale", "[2-4]"], "passed"),
    (["TestModel", "test_scale", "[3-7]"], "failed"),
]
marker = os.environ["TEMPEST_TEST_MARKER"]


def emit(event, **fields):
    print(marker + json.dumps(dict(fields, event=event)), flush=True)


tests = []
for names, status in cases:
    parameter = names[-1].startswith("[")
    definition = names[-2] if parameter else names[-1]
    line = next(number for number, text in enumerate(source, 1)
                if text.lstrip().startswith("def " + definition + "("))
    nodeid = file + "::" + "::".join(names[:-1] if parameter else names)
    if parameter:
        nodeid += names[-1]
    selectors = arguments[4:]
    if selectors and not any(
        nodeid == selector or nodeid.startswith(selector + "::") or nodeid.startswith(selector + "[")
        for selector in selectors
    ):
        continue
    messages = ["unexpected result: 6 != 7"] if status == "failed" else []
    emit("start", file=file, names=names, nodeid=nodeid)
    emit("result", file=file, names=names, nodeid=nodeid, status=status, line=line,
         duration=12, messages=messages)
    tests.append({
        "nodeid": nodeid,
        "ancestorTitles": names[:-1],
        "title": names[-1],
        "status": status,
        "location": {"line": line},
        "duration": 12,
        "failureMessages": messages,
    })

failed = any(test["status"] == "failed" for test in tests)
files = []
if tests:
    emit("file", file=file, failed=failed, message=None)
    files.append({
        "name": file,
        "status": "failed" if failed else "passed",
        "assertionResults": tests,
    })
Path(os.environ["TEMPEST_TEST_REPORT"]).write_text(json.dumps({"testResults": files}))
sys.exit(1 if failed else 0)
