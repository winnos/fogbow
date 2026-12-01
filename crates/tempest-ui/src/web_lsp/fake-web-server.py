#!/usr/bin/python3
"""Record stdio LSP traffic and publish diagnostics for each open snapshot."""
import json
import os
import sys


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


languages = {}
while header := sys.stdin.buffer.readline():
    length = int(header.split(b":", 1)[1])
    while sys.stdin.buffer.readline() != b"\r\n":
        pass
    message = json.loads(sys.stdin.buffer.read(length))
    with open(f"web-lsp-{os.getpid()}.jsonl", "a") as log:
        log.write(json.dumps(message) + "\n")
    method = message.get("method")
    if method == "initialize":
        send(id=message["id"], result={"capabilities": {"textDocumentSync": 2}})
    elif method in ("textDocument/didOpen", "textDocument/didChange"):
        document = message["params"]["textDocument"]
        uri = document["uri"]
        if method == "textDocument/didOpen":
            languages[uri] = document["languageId"]
        language = languages[uri]
        send(method="textDocument/publishDiagnostics", params={
            "uri": uri,
            "version": document["version"],
            "diagnostics": [{
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                "severity": 2,
                "source": language,
                "code": "fake-web-warning",
                "message": f"{language} snapshot {document['version']}",
            }],
        })
    elif method == "textDocument/didClose":
        del languages[message["params"]["textDocument"]["uri"]]
    elif method == "shutdown":
        send(id=message["id"], result=None)
    elif method == "exit":
        break
