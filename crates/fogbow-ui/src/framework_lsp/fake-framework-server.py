#!/usr/bin/python3
"""A deterministic stdio language server for framework integration tests."""
import json
from pathlib import Path
import os
import re
import sys
import time
from urllib.parse import unquote, urlsplit


def wait_for_release(marker):
    deadline = time.monotonic() + 10
    while Path(marker).exists() and time.monotonic() < deadline:
        time.sleep(0.01)


def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def point(text, offset):
    prefix = text[:offset]
    return {"line": prefix.count("\n"),
            "character": len(prefix.rsplit("\n", 1)[-1].encode("utf-16-le")) // 2}


def offset(text, point):
    lines = text.split("\n")
    row = point["line"]
    prefix = lines[row].encode("utf-16-le")[:2 * point["character"]].decode("utf-16-le")
    return sum(len(line) + 1 for line in lines[:row]) + len(prefix)


def diagnostic(text, start, end, message):
    return {"range": {"start": point(text, start), "end": point(text, end)},
            "severity": 2, "source": personality, "message": message}


def bridge(command, uri):
    request_id = len(bridge_requests) + 1
    bridge_requests.append(request_id)
    if command == "_vue:getComponentNames":
        send(method="tsserver/request", params=[[request_id, command, [unquote(urlsplit(uri).path)]]])
        return request_id
    send(method="tsserver/request", params=[[request_id, command, {
        "file": unquote(urlsplit(uri).path),
    }]])
    return request_id


personality = Path(sys.argv[0]).name
metadata = {"pid": os.getpid(), "argv": sys.argv, "personality": personality}
Path("server.json").write_text(json.dumps(metadata))
documents = {}
bridge_requests = []
pending_completions = {}

while header := sys.stdin.buffer.readline():
    length = int(header.split(b":", 1)[1])
    while (separator := sys.stdin.buffer.readline()) and separator != b"\r\n":
        pass
    if not separator:
        break
    message = json.loads(sys.stdin.buffer.read(length))
    with open("traffic.jsonl", "a") as log:
        log.write(json.dumps(message) + "\n")
    with open(f"traffic-{personality}.jsonl", "a") as log:
        log.write(json.dumps(message) + "\n")
    method = message.get("method")
    params = message.get("params") or {}
    request_id = message.get("id")
    if method == "initialize":
        if personality == "typescript-language-server":
            wait_for_release("hold-typescript-initialize")
        metadata["initializationOptions"] = params.get("initializationOptions")
        Path("server.json").write_text(json.dumps(metadata))
        Path(f"server-{personality}.json").write_text(json.dumps(metadata))
        capabilities = {
            "textDocumentSync": 2, "positionEncoding": "utf-16",
            "completionProvider": {"triggerCharacters": [".", "<", ":"], "resolveProvider": True},
            "hoverProvider": True, "definitionProvider": True,
        }
        if personality == "typescript-language-server":
            capabilities["executeCommandProvider"] = {"commands": ["typescript.tsserverRequest"]}
        if Path("alias-references.json").is_file():
            capabilities["referencesProvider"] = True
        send(id=request_id, result={"capabilities": capabilities,
                                    "serverInfo": {"name": personality}})
    elif method == "initialized" and personality == "svelteserver":
        send(id="configuration", method="workspace/configuration",
             params={"items": [{"section": "svelte"}]})
    elif method in ("textDocument/didOpen", "textDocument/didChange"):
        doc = params["textDocument"]
        uri = doc["uri"]
        if method == "textDocument/didOpen":
            text, language = doc["text"], doc["languageId"]
        else:
            text, language = documents[uri]
            for change in params["contentChanges"]:
                if "range" in change:
                    start = offset(text, change["range"]["start"])
                    end = offset(text, change["range"]["end"])
                    text = text[:start] + change["text"] + text[end:]
                else:
                    text = change["text"]
        documents[uri] = text, language
        diagnostics = [diagnostic(text, match.start(), match.end(), "FAKE_ERROR")
                       for match in re.finditer("FAKE_ERROR", text)]
        if method == "textDocument/didOpen" and personality == "vue-language-server":
            bridge("_vue:projectInfo", uri)
            send(method="test/ignoredFrameworkNotification", params={})
        if personality == "ngserver":
            send(method="angular/projectLoadingStart", params={})
            if uri.endswith(".ts") and (inline := re.search(r"\btemplate\s*:\s*[`'\"]", text)):
                first = re.search(r"\S", text[inline.end():])
                if first:
                    start = inline.end() + first.start()
                    diagnostics.append(diagnostic(text, start, start + 1, "Angular template problem"))
                if Path("duplicate-ts-diagnostics").exists():
                    diagnostics.append(diagnostic(text, 0, 1, "TypeScript problem"))
            send(method="angular/projectLoadingFinish", params={})
        send(method="textDocument/publishDiagnostics",
             params={"uri": uri, "version": doc["version"], "diagnostics": diagnostics})
    elif method == "textDocument/didClose":
        documents.pop(params["textDocument"]["uri"], None)
    elif method == "textDocument/completion":
        uri = params["textDocument"]["uri"]
        text, language = documents[uri]
        start = offset(text, params["position"])
        if personality == "vue-language-server" and any(
            match.start(1) <= start <= match.end(1)
            for match in re.finditer(r"<template\b[^>]*>(.*?)</template>", text, re.S)
        ):
            pending_completions[bridge("_vue:getComponentNames", uri)] = request_id
        elif personality == "typescript-language-server" and language == "vue":
            send(id=request_id, result=[{"label": "ts-in-vue"}])
        else:
            send(id=request_id, result=[{"label": f"{personality}-{i}"} for i in range(1, 4)])
    elif method == "tsserver/response":
        for bridge_id, body in params:
            if bridge_id in pending_completions:
                names = (body or {}).get("names", [])
                send(id=pending_completions.pop(bridge_id),
                     result=[{"label": names[0]}] if names else [])
    elif method == "completionItem/resolve":
        send(id=request_id, result=dict(params, detail=f"Resolved by {personality}"))
    elif method == "textDocument/hover":
        send(id=request_id, result={"contents": {"kind": "markdown", "value": f"**{personality} hover**"}})
    elif method == "textDocument/references" and Path("alias-references.json").is_file():
        send(id=request_id, result=json.loads(Path("alias-references.json").read_text()))
    elif method == "textDocument/definition" and Path("no-framework-definitions").exists():
        send(id=request_id, result=None)
    elif method == "textDocument/definition":
        target = Path(unquote(urlsplit(params["textDocument"]["uri"]).path)).with_name("server-target.ts")
        if personality == "ngserver" and uri.endswith(".ts"):
            text, language = documents[uri]
            byte = offset(text, params["position"])
            if any(match.start(1) <= byte <= match.end(1)
                   for match in re.finditer(r"templateUrl\s*:\s*[\x27\x22]([^\x27\x22]+)", text)):
                target = target.with_name("hero.component.html")
        start = {"line": 0, "character": 0}
        location = {"uri": target.as_uri(), "range": {"start": start, "end": start}}
        if Path("multiple-framework-definitions").exists():
            sibling = target.with_name("server-other.ts")
            send(id=request_id, result=[location, dict(location, uri=sibling.as_uri())])
        else:
            send(id=request_id, result=location)
    elif method == "workspace/executeCommand" and params.get("command") == "typescript.tsserverRequest":
        command = params["arguments"][0]
        args = params["arguments"][1]
        if isinstance(args, dict) and args.get("hold"):
            wait_for_release("hold-typescript-request")
        send(id=request_id, result={"type": "response", "success": True,
                                    "body": {"command": command, "names": ["HelloCard"]}})
    elif method == "workspace/configuration":
        send(id=request_id, result=[{} for _ in params.get("items", [])])
    elif method == "shutdown":
        send(id=request_id, result=None)
    elif method == "exit":
        break
