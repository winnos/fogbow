# SPDX-License-Identifier: MIT
"""Write pytest results using Tempest's test event and report formats."""

import json
import os
from pathlib import Path
import sys


def pytest_configure(config):
    config.pluginmanager.register(Reporter(config.rootpath), "tempest-pytest-results")


class Reporter:
    def __init__(self, root):
        self.root = root
        self.marker = os.environ.get("TEMPEST_TEST_MARKER")
        self.output = os.environ.get("TEMPEST_TEST_REPORT")
        self.items = {}
        self.phases = {}
        self.results = {}
        self.collection_errors = {}

    def emit(self, event, **fields):
        if self.marker is not None:
            print(self.marker + json.dumps(dict(fields, event=event)), file=sys.__stdout__, flush=True)

    def pytest_collection_modifyitems(self, items):
        for item in items:
            _, _, suffix = item.nodeid.partition("::")
            if not suffix:
                continue
            file = str(item.path.resolve())
            definition, bracket, parameter = suffix.partition("[")
            names = definition.split("::")
            if bracket:
                names.append(bracket + parameter)
            self.items[item.nodeid] = (file, names, file + "::" + suffix)

    def pytest_collectreport(self, report):
        if not report.failed:
            return
        file = (self.root / report.fspath).resolve()
        if file.is_file():
            self.collection_errors.setdefault(str(file), []).append(report.longreprtext)

    def pytest_runtest_logstart(self, nodeid, location):
        if nodeid in self.items:
            file, names, canonical_id = self.items[nodeid]
            self.emit("start", file=file, names=names, nodeid=canonical_id)

    def pytest_runtest_logreport(self, report):
        item = self.items.get(report.nodeid)
        if item is None:
            return
        phases = self.phases.setdefault(report.nodeid, [])
        phases.append(report)
        if report.when != "teardown":
            return

        file, names, nodeid = item
        messages = [phase.longreprtext for phase in phases if phase.failed]
        status = "passed"
        if messages:
            status = "failed"
        elif any(phase.skipped for phase in phases):
            status = "skipped"
        line = None if report.location[1] is None else report.location[1] + 1
        duration = sum(phase.duration for phase in phases) * 1000
        self.emit(
            "result", file=file, names=names, nodeid=nodeid, line=line,
            status=status, messages=messages, duration=duration,
        )
        self.results.setdefault(file, []).append({
            "nodeid": nodeid,
            "ancestorTitles": names[:-1],
            "title": names[-1],
            "status": status,
            "location": {"line": line},
            "duration": duration,
            "failureMessages": messages,
        })
        del self.phases[report.nodeid]

    def pytest_sessionfinish(self):
        files = []
        for file in dict.fromkeys((*self.results, *self.collection_errors)):
            tests = self.results.get(file, [])
            message = "\n".join(self.collection_errors.get(file, [])) or None
            failed = message is not None or any(test["status"] == "failed" for test in tests)
            self.emit("file", file=file, failed=failed, message=message)
            files.append({
                "name": file,
                "status": "failed" if failed else "passed",
                "message": message,
                "assertionResults": tests,
            })
        if self.output is not None:
            Path(self.output).write_text(json.dumps({"testResults": files}), encoding="utf-8")
