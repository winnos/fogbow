#!/usr/bin/python3
"""Record stdio LSP traffic and publish diagnostics for each open snapshot."""
import json
import os
import sys
import time


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


languages = {}
tailwind = os.path.basename(sys.argv[0]) == "tailwindcss-language-server"
while header := sys.stdin.buffer.readline():
    length = int(header.split(b":", 1)[1])
    while sys.stdin.buffer.readline() != b"\r\n":
        pass
    message = json.loads(sys.stdin.buffer.read(length))
    with open(f"web-lsp-{os.getpid()}.jsonl", "a") as log:
        log.write(json.dumps(message) + "\n")
    method = message.get("method")
    if method == "initialize":
        can_format = not os.path.exists("no-web-formatter")
        send(id=message["id"], result={"capabilities": {
            "textDocumentSync": 2,
            "completionProvider": {"resolveProvider": True,
                                   "triggerCharacters": list(" -:/![](") if tailwind else [":", "<"]},
            "hoverProvider": True,
            "documentFormattingProvider": can_format,
            "documentRangeFormattingProvider": can_format,
        }})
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
                "source": "tailwindcss" if tailwind else language,
                "code": "cssConflict" if tailwind else "fake-web-warning",
                "message": "'p-2' applies the same CSS properties as 'p-4'." if tailwind else f"{language} snapshot {document['version']}",
            }],
        })
    elif method == "textDocument/didClose":
        del languages[message["params"]["textDocument"]["uri"]]
    elif method in ("textDocument/completion", "textDocument/hover",
                    "textDocument/formatting", "textDocument/rangeFormatting"):
        params = message["params"]
        uri = params["textDocument"]["uri"]
        language = languages[uri]
        if method == "textDocument/completion":
            if tailwind:
                result = [
                    {"label": "bg-red-500", "kind": 16, "documentation": "#ef4444",
                     "data": {"origin": "tailwind"}},
                    {"label": "flex", "kind": 12, "data": {"origin": "tailwind"}},
                ]
                send(id=message["id"], result=result)
                continue
            if language == "html":
                label = "img" if params["position"]["line"] == 0 else "class"
            elif language == "typescriptreact":
                label = "typeProperty"
            else:
                label = "red" if params["context"].get("triggerCharacter") == ":" else "color"
            result = [{"label": label, "data": {"origin": language}}]
        elif method == "textDocument/hover":
            deadline = time.monotonic() + 4
            while os.path.exists("hold-web-hover") and time.monotonic() < deadline:
                time.sleep(.01)
            result = {"contents": {"kind": "markdown", "value":
                      "```css\n.bg-red-500 { background-color: #ef4444; }\n```"
                      if tailwind else f"**{language} hover**"}}
        else:
            with open("web-format-edits.json") as edits:
                result = json.load(edits)
        send(id=message["id"], result=result)
    elif method == "completionItem/resolve":
        item = message["params"]
        origin = item["data"]["origin"]
        if (origin == "tailwind" if tailwind else origin in languages.values()):
            item["documentation"] = {"kind": "markdown", "value": f"**{origin} resolved**"}
            send(id=message["id"], result=item)
        else:
            send(id=message["id"], error={"code": -32602, "message": "Wrong origin"})
    elif method == "shutdown":
        send(id=message["id"], result=None)
    elif method == "exit":
        break
