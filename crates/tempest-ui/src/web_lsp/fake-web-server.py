#!/usr/bin/python3
"""Record stdio LSP traffic and publish diagnostics for each open snapshot."""
import json
import os
from pathlib import Path
import re
import sys
import time


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


languages = {}
texts = {}
tailwind = os.path.basename(sys.argv[0]) == "tailwindcss-language-server"
vocabulary_path = "tailwind-unknown-vocabulary.json"
oracle = tailwind and os.path.exists(vocabulary_path)
configuration_requests = 0
oracle_hovers = 0


def offset(text, position):
    lines = text.split("\n")
    line, units = position["line"], position["character"]
    prefix = lines[line].encode("utf-16-le")[:units * 2].decode("utf-16-le")
    return sum(len(line) + 1 for line in lines[:line]) + len(prefix)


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
                                   "triggerCharacters": list(" -:/![](") if tailwind else [":", "<", "/"]},
            "hoverProvider": True,
            "definitionProvider": not tailwind,
            "documentFormattingProvider": can_format,
            "documentRangeFormattingProvider": can_format,
        }})
    elif method == "workspace/didChangeConfiguration":
        settings = message["params"]["settings"]
        if "tailwindCSS" in settings:
            sections = ["tailwindCSS.validate"]
        elif "html" in settings:
            sections = ["html.validate.styles", "html.validate.scripts", "css.validate"]
        elif "css" in settings:
            sections = ["css.validate", "scss.validate", "less.validate"]
        else:
            continue
        configuration_requests += 1
        send(id=f"validation-{configuration_requests}", method="workspace/configuration",
             params={"items": [{"section": section} for section in sections]})
    elif method in ("textDocument/didOpen", "textDocument/didChange"):
        document = message["params"]["textDocument"]
        uri = document["uri"]
        if method == "textDocument/didOpen":
            languages[uri] = document["languageId"]
            if oracle:
                texts[uri] = document["text"]
        elif oracle:
            for change in message["params"]["contentChanges"]:
                text = texts[uri]
                if "range" in change:
                    start = offset(text, change["range"]["start"])
                    end = offset(text, change["range"]["end"])
                    texts[uri] = text[:start] + change["text"] + text[end:]
                else:
                    texts[uri] = change["text"]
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
        uri = message["params"]["textDocument"]["uri"]
        del languages[uri]
        texts.pop(uri, None)
    elif method == "@/tailwindCSS/getProject" and tailwind:
        result = None
        if oracle and not message["params"]["uri"].endswith("unmapped.tsx"):
            result = {"version": "2.2.19" if message["params"]["uri"].endswith("legacy.tsx")
                      else "3.4.19"}
        send(id=message["id"], result=result)
    elif method == "textDocument/definition" and not tailwind:
        position = {"line": 0, "character": 3}
        send(id=message["id"], result={
            "uri": Path("server-target.css").resolve().as_uri(),
            "range": {"start": position, "end": position},
        })
    elif method in ("textDocument/completion", "textDocument/hover",
                    "textDocument/formatting", "textDocument/rangeFormatting"):
        if tailwind and method in ("textDocument/completion", "textDocument/hover") and os.path.exists("stall-tailwind"):
            continue
        params = message["params"]
        uri = params["textDocument"]["uri"]
        language = languages[uri]
        if method == "textDocument/completion":
            if tailwind:
                if os.path.exists("slow-tailwind-completion"):
                    time.sleep(.5)
                result = [
                    {"label": "bg-red-500", "kind": 16, "documentation": "#ef4444",
                     "data": {"origin": "tailwind"}},
                    {"label": "flex", "kind": 12, "data": {"origin": "tailwind"}},
                ]
                if os.path.exists("tailwind-completion-count"):
                    with open("tailwind-completion-count") as count:
                        result = [{"label": f"bg-tone-{index}", "kind": 16,
                                   "documentation": f"#{index:06x}",
                                   "data": {"origin": "tailwind"}}
                                  for index in range(int(count.read()))]
                send(id=message["id"], result=result)
                continue
            if os.path.exists("empty-primary-completion"):
                send(id=message["id"], result=[])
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
            if oracle:
                oracle_hovers += 1
                if oracle_hovers <= 4 and os.path.exists("stall-first-tailwind-hovers"):
                    continue
                text = texts[uri]
                start = offset(text, params["position"])
                class_name = re.match(r"""[^\s"'<>]+""", text[start:]).group()
                with open(vocabulary_path) as file:
                    known = class_name in json.load(file)
                if not known:
                    result = None
                else:
                    result = {"contents": {"kind": "markdown", "value":
                              f"```css\n.{class_name} {{ display: flex; }}\n```"}}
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
