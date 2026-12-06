#!/usr/bin/python3
"""Offline rust-analyzer peer with a Cargo-like, separately grouped child."""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def publish_diagnostic(doc):
    send(method="textDocument/publishDiagnostics", params={
        "uri": doc["uri"],
        "version": doc["version"],
        "diagnostics": [{
            "range": {"start": position, "end": {"line": 0, "character": 2}},
            "severity": 2,
            "source": "rust-analyzer",
            "message": "Rust test diagnostic",
        }],
    })


def rename_ranges(doc):
    return [
        {"start": {"line": line, "character": match.start()},
         "end": {"line": line, "character": match.end()}}
        for line, text in enumerate(doc["text"].splitlines())
        for match in re.finditer(r"\bold\b", text)
    ]


def action_edit(doc, stale=False):
    return {"documentChanges": [{
        "textDocument": {"uri": doc["uri"], "version": doc["version"] - int(stale)},
        "edits": [{"range": {"start": {"line": 0, "character": 11},
                             "end": {"line": 0, "character": 14}}, "newText": "new"}],
    }]}


def start_cargo():
    return subprocess.Popen(
        ["/bin/sh", "-c", '/bin/sleep 30 & child=$!; echo "$$ $child" > rust-cargo-pids; wait'],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )


if Path(sys.argv[0]).name == "rust-analyzer":
    assert not sys.argv[1:], sys.argv
Path("rust-analyzer-argv.json").write_text(json.dumps(sys.argv))
with open("rust-analyzer-started", "w") as marker:
    marker.write(str(os.getpid()))
cargo_on_save = Path("rust-cargo-on-save").exists()
cargo = None if cargo_on_save else start_cargo()
documents = {}
position = {"line": 0, "character": 0}
configuration_requests = 0

while header := sys.stdin.buffer.readline():
    length = int(header.split(b":", 1)[1])
    while sys.stdin.buffer.readline() != b"\r\n":
        pass
    message = json.loads(sys.stdin.buffer.read(length))
    with open("rust-analyzer.jsonl", "a") as log:
        log.write(json.dumps(message) + "\n")
    method = message.get("method")
    if method == "initialize":
        action_capabilities = Path("rust-action-capabilities.json")
        actions = {"referencesProvider": True, "codeActionProvider": {"resolveProvider": True}}
        if action_capabilities.exists():
            actions = json.loads(action_capabilities.read_text())
        send(id=message["id"], result={"capabilities": {
            "textDocumentSync": {"openClose": True, "change": 2, "save": True},
            "completionProvider": {"resolveProvider": True, "triggerCharacters": [".", ":"]},
            "hoverProvider": True,
            "definitionProvider": True,
            **actions,
            "renameProvider": {"prepareProvider": True},
            "documentHighlightProvider": True,
            "inlayHintProvider": True,
            "signatureHelpProvider": {},
            "documentFormattingProvider": True,
            "documentRangeFormattingProvider": Path("rust-range-formatting").exists(),
        }})
        experimental = message["params"]["capabilities"].get("experimental", {})
        client_commands = experimental.get("commands", {}).get("commands", [])
    elif method in ("initialized", "workspace/didChangeConfiguration"):
        if method == "initialized" and cargo_on_save:
            send(id="cargo-progress-create", method="window/workDoneProgress/create",
                 params={"token": "cargo-on-save"})
        configuration_requests += 1
        send(id=f"rust-config-{configuration_requests}", method="workspace/configuration",
             params={"items": [{"section": "rust-analyzer"}]})
    elif method == "textDocument/didOpen":
        doc = message["params"]["textDocument"]
        assert doc["languageId"] == "rust"
        documents[doc["uri"]] = doc
        publish_diagnostic(doc)
    elif method == "textDocument/didClose":
        del documents[message["params"]["textDocument"]["uri"]]
    elif method == "textDocument/completion":
        assert message["params"]["textDocument"]["uri"] in documents
        send(id=message["id"], result={"isIncomplete": False, "items": [
            {"label": "HashMap", "kind": 22, "data": {"import": "std::collections::HashMap"}},
        ]})
    elif method == "completionItem/resolve":
        item = message["params"]
        item["documentation"] = {"kind": "markdown", "value": "**Rust completion**"}
        item["additionalTextEdits"] = [{
            "range": {"start": position, "end": position},
            "newText": f"use {item['data']['import']};\n",
        }]
        send(id=message["id"], result=item)
    elif method == "textDocument/hover":
        assert message["params"]["textDocument"]["uri"] in documents
        send(id=message["id"], result={
            "contents": {"kind": "markdown", "value": "**Rust hover**"},
        })
        refresh = Path("refresh-rust-inlay")
        if refresh.exists():
            refresh.unlink()
            send(id="rust-inlay-refresh", method="workspace/inlayHint/refresh", params=None)
    elif method in ("textDocument/definition", "textDocument/references"):
        assert message["params"]["textDocument"]["uri"] in documents
        request = method.split("/")[1]
        pause = Path(f"pause-rust-{request}")
        result = "rust-definitions.json" if request == "definition" else "rust-references.json"
        deadline = time.monotonic() + 2
        while pause.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        send(id=message["id"], result=json.loads(Path(result).read_text()))
    elif method == "shutdown":
        if not Path("stall-rust-shutdown").exists():
            send(id=message["id"], result=None)
    elif method in ("exit", "tempest-test/crash"):
        if cargo is not None:
            os.killpg(cargo.pid, signal.SIGKILL)
            cargo.wait()
        if method == "tempest-test/crash":
            sys.exit(1)
        break
    elif method == "textDocument/didChange":
        doc = message["params"]["textDocument"]
        documents[doc["uri"]]["version"] = doc["version"]
    elif method == "textDocument/didSave" and cargo_on_save and cargo is None:
        send(method="$/progress", params={
            "token": "cargo-on-save",
            "value": {"kind": "begin", "title": "Checking Cargo workspace"},
        })
        cargo = start_cargo()
    elif method in ("textDocument/prepareRename", "textDocument/documentHighlight", "textDocument/rename"):
        params = message["params"]
        doc = documents[params["textDocument"]["uri"]]
        ranges = rename_ranges(doc)
        cursor = params["position"]
        selected = next((span for span in ranges
                         if span["start"]["line"] == cursor["line"]
                         and span["start"]["character"] <= cursor["character"] < span["end"]["character"]), None)
        request = message["id"]
        if method == "textDocument/documentHighlight":
            send(id=request, result=[{"range": span, "kind": 1} for span in ranges])
        elif method == "textDocument/prepareRename":
            send(id=request, result=selected)
        elif Path("refuse-rust-rename").exists():
            send(id=request, error={"code": -32602, "message": "Choose a different Rust name"})
        else:
            assert selected is not None
            changes = [
                {"textDocument": {"uri": opened["uri"], "version": opened["version"]},
                 "edits": [{"range": span, "newText": params["newName"]} for span in edits]}
                for opened in documents.values()
                if (edits := rename_ranges(opened))
            ]
            send(id=request, result={"documentChanges": changes})
    elif method == "textDocument/inlayHint":
        params = message["params"]
        assert params["textDocument"]["uri"] in documents
        reply = Path("rust-inlay-hints.json")
        send(id=message["id"], result=json.loads(reply.read_text()) if reply.exists() else [])
    elif method == "textDocument/codeAction":
        doc = documents[message["params"]["textDocument"]["uri"]]
        scenario = Path("rust-code-action")
        actions = []
        if scenario.exists():
            case = scenario.read_text()
            action = {
                "title": "Repair Rust call",
                "kind": {"inline": "quickfix", "rename": "refactor.extract",
                         "signature": "refactor.rewrite"}.get(case, ""),
            }
            if case == "inline":
                action["edit"] = action_edit(doc)
            else:
                action["data"] = {"case": case, "uri": doc["uri"], "version": doc["version"]}
            actions.append(action)
        send(id=message["id"], result=actions)
    elif method == "codeAction/resolve":
        action = message["params"]
        data = action.pop("data")
        doc = documents[data["uri"]]
        assert doc["version"] == data["version"]
        case = data["case"]
        action["edit"] = action_edit(doc, stale=case == "stale")
        command = {"rename": "rust-analyzer.rename", "signature": "rust-analyzer.triggerParameterHints",
                   "unknown": "rust-analyzer.unknown"}.get(case)
        if command in client_commands or case == "unknown":
            action["command"] = {"title": command, "command": command}
        send(id=message["id"], result=action)
    elif method == "textDocument/signatureHelp":
        assert message["params"]["textDocument"]["uri"] in documents
        send(id=message["id"], result={"signatures": [{"label": "fn new()", "parameters": []}]})
    elif method in ("textDocument/formatting", "textDocument/rangeFormatting"):
        assert message["params"]["textDocument"]["uri"] in documents
        if method == "textDocument/rangeFormatting":
            assert Path("rust-range-formatting").exists()
        if Path("rust-format-error").exists():
            send(id=message["id"], error={"code": -32603, "message": "rustfmt component is missing"})
        else:
            send(id=message["id"], result=json.loads(Path("rust-format-edits.json").read_text()))
    elif method == "workspace/executeCommand":
        raise AssertionError("rust-analyzer has no executeCommandProvider")
    elif method in ("rust-analyzer/cancelFlycheck", "rust-analyzer/clearFlycheck"):
        assert message["params"] is None, message
        if method == "rust-analyzer/clearFlycheck" and Path("rust-publish-during-power-save").exists():
            for doc in documents.values():
                publish_diagnostic(doc)
            send(id="rust-paused-diagnostic-barrier", method="workspace/configuration",
                 params={"items": [{"section": "rust-analyzer"}]})
    elif method == "rust-analyzer/runFlycheck":
        assert message["params"] == {"textDocument": None}, message
        for doc in documents.values():
            publish_diagnostic(doc)
