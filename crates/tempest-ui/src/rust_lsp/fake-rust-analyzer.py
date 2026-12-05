#!/usr/bin/python3
"""Offline rust-analyzer peer with a Cargo-like, separately grouped child."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


assert not sys.argv[1:], sys.argv
with open("rust-analyzer-started", "w") as marker:
    marker.write(str(os.getpid()))
cargo = subprocess.Popen(
    ["/bin/sh", "-c", '/bin/sleep 30 & child=$!; echo "$$ $child" > rust-cargo-pids; wait'],
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
    start_new_session=True,
)
documents = {}
position = {"line": 0, "character": 0}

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
        actions = {"referencesProvider": True, "codeActionProvider": True}
        if action_capabilities.exists():
            actions = json.loads(action_capabilities.read_text())
        send(id=message["id"], result={"capabilities": {
            "textDocumentSync": {"openClose": True, "change": 2, "save": True},
            "completionProvider": {"resolveProvider": True, "triggerCharacters": [".", ":"]},
            "hoverProvider": True,
            "definitionProvider": True,
            **actions,
        }})
    elif method == "textDocument/didOpen":
        doc = message["params"]["textDocument"]
        assert doc["languageId"] == "rust"
        documents[doc["uri"]] = doc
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
    elif method == "exit":
        os.killpg(cargo.pid, signal.SIGKILL)
        cargo.wait()
        break
