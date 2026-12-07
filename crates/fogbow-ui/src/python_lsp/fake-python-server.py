#!/usr/bin/python3
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
from urllib.parse import unquote, urlsplit


personality = Path(sys.argv[0]).name
args = sys.argv[1:]
is_ruff = personality == "ruff"
if is_ruff:
    if not args or args[0] != "server" or "--stdio" in args:
        sys.exit("expected bare ruff server")
elif personality != "basedpyright-langserver" or "--stdio" not in args:
    sys.exit("expected basedpyright-langserver --stdio")

root = Path.cwd()
metadata = {"personality": personality, "pid": os.getpid(), "argv": sys.argv, "cwd": str(root)}
launcher = None
documents = {}
configuration = ["basedpyright", "basedpyright.analysis", "python"]
clean_exit = False


def start_process_tree():
    # Start a descendant in the server group to exercise group cleanup.
    script = """
import subprocess
child = subprocess.Popen(["/bin/sleep", "300"], stdout=subprocess.DEVNULL)
print(child.pid, flush=True)
child.wait()
"""
    child = subprocess.Popen(
        [sys.executable, "-c", script], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        text=True,
    )
    metadata.update(child_pid=child.pid, grandchild_pid=int(child.stdout.readline()))
    child.stdout.close()
    return child


def receive():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if not line.strip():
            break
        name, value = line.split(b":", 1)
        headers[name.lower()] = value.strip()
    return json.loads(sys.stdin.buffer.read(int(headers[b"content-length"])))


def send(**message):
    data = json.dumps(dict(message, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
    sys.stdout.buffer.flush()


def span(line, start, end):
    return {
        "start": {"line": line, "character": start},
        "end": {"line": line, "character": end},
    }


def apply_changes(text, changes):
    def offset(position):
        lines = text.split("\n")
        row = position["line"]
        units = position["character"]
        prefix = lines[row].encode("utf-16-le")[:units * 2].decode("utf-16-le")
        return sum(len(line) + 1 for line in lines[:row]) + len(prefix)

    for change in changes:
        if "range" in change:
            start = offset(change["range"]["start"])
            end = offset(change["range"]["end"])
            text = text[:start] + change["text"] + text[end:]
        else:
            text = change["text"]
    return text


def diagnostics(text):
    diagnostics = []
    for line, content in enumerate(text.splitlines()):
        if is_ruff:
            pattern = r"^\s*import\s+(os)\s*(?:#.*)?$"
            code, message, group = "F401", "`os` imported but unused", 1
        else:
            pattern = r"\bFAKE_ERROR\b"
            code, message, group = "reportArgumentType", "Fake Python type error", 0
        for match in re.finditer(pattern, content):
            start, end = match.span(group)
            diagnostics.append({
                "range": span(line, start, end), "severity": 1,
                "source": "Ruff" if is_ruff else "basedpyright", "code": code,
                "message": message,
            })
    return diagnostics


def remove_import(uri, diagnostic):
    line = diagnostic["range"]["start"]["line"]
    lines = documents[uri].splitlines()
    edit_range = span(line, 0, len(lines[line]))
    if line + 1 < len(lines) or documents[uri].endswith("\n"):
        edit_range["end"] = {"line": line + 1, "character": 0}
    changes = {uri: [{"range": edit_range, "newText": ""}]}
    if (root / "cross-file-fixes").exists():
        changes[(root / "other.py").as_uri()] = [{"range": span(0, 0, 0), "newText": "# edit\n"}]
    return {"changes": changes}


def definition(uri):
    if (root / "no-definitions").is_file():
        return None
    source = Path(unquote(urlsplit(uri).path))
    model = source.with_name("models.py")
    if not model.is_file() and (root / "src/app/models.py").is_file():
        model = root / "src/app/models.py"
    locations = [{"uri": model.as_uri(), "range": span(8, 6, 11)}]
    if (root / "two-definitions").exists():
        locations.append({"uri": model.as_uri(), "range": span(22, 6, 13)})
        return locations
    return locations[0]


try:
    launcher = start_process_tree()
    (root / ("ruff-pids" if is_ruff else "python-pids")).write_text(
        " ".join(str(metadata[key]) for key in ("pid", "child_pid", "grandchild_pid"))
    )
    (root / ("ruff-server.json" if is_ruff else "server.json")).write_text(json.dumps(metadata))
    with (root / ("ruff-traffic.jsonl" if is_ruff else "traffic.jsonl")).open("a", buffering=1) as traffic:
        while True:
            message = receive()
            if message is None:
                break
            traffic.write(json.dumps(message) + "\n")
            method = message.get("method")
            request = message.get("id")
            params = message.get("params") or {}
            uri = params.get("textDocument", {}).get("uri")
            if method == "initialize":
                capabilities = {"textDocumentSync": 2, "positionEncoding": "utf-16"}
                if is_ruff:
                    capabilities.update(
                        codeActionProvider={"resolveProvider": True},
                        documentFormattingProvider=True, documentRangeFormattingProvider=True,
                    )
                else:
                    capabilities.update(
                        completionProvider={"triggerCharacters": ["."]},
                        hoverProvider=True, definitionProvider=True,
                    )
                send(id=request, result={"capabilities": capabilities, "serverInfo": {"name": personality}})
            elif method == "initialized" and not is_ruff:
                send(
                    id="configuration", method="workspace/configuration",
                    params={"items": [{"section": section} for section in configuration]},
                )
            elif method is None and request == "configuration":
                (root / "configuration.json").write_text(json.dumps(message.get("result")))
            elif method in ("textDocument/didOpen", "textDocument/didChange"):
                if method == "textDocument/didOpen":
                    documents[uri] = params["textDocument"]["text"]
                else:
                    documents[uri] = apply_changes(documents[uri], params["contentChanges"])
                send(method="textDocument/publishDiagnostics",
                     params={"uri": uri, "diagnostics": diagnostics(documents[uri])})
            elif method == "textDocument/completion" and not is_ruff:
                send(id=request, result=[{"label": name} for name in ("Model", "Metrics", "train")])
            elif method == "textDocument/hover" and not is_ruff:
                send(id=request, result={"contents": {"kind": "markdown", "value": "`class Model`"}})
            elif method == "textDocument/definition" and not is_ruff:
                send(id=request, result=definition(uri))
            elif method == "textDocument/codeAction" and is_ruff:
                actions = []
                for diagnostic in params["context"]["diagnostics"]:
                    if diagnostic.get("code") != "F401":
                        continue
                    action = {
                        "title": "Remove unused import", "kind": "quickfix",
                        "diagnostics": [diagnostic],
                    }
                    if (root / "resolve-fixes").exists():
                        action["data"] = {"uri": uri, "diagnostic": diagnostic}
                    else:
                        action["edit"] = remove_import(uri, diagnostic)
                    actions.append(action)
                send(id=request, result=actions)
            elif method == "codeAction/resolve" and is_ruff:
                data = params["data"]
                send(id=request, result=dict(params, edit=remove_import(data["uri"], data["diagnostic"])))
            elif method in ("textDocument/formatting", "textDocument/rangeFormatting") and is_ruff:
                deadline = time.monotonic() + 4
                while (root / "format-hold").exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
                if (root / "format-error").exists():
                    send(id=request, error={"code": -32603, "message": "Ruff fixture formatting failed"})
                    continue
                selected = params.get("range")
                edits = []
                for line, content in enumerate(documents[uri].splitlines()):
                    if selected and not selected["start"]["line"] <= line <= selected["end"]["line"]:
                        continue
                    start = content.find("x=1")
                    if start >= 0:
                        edits.append({"range": span(line, start, start + 3), "newText": "x = 1"})
                        break
                send(id=request, result=edits)
            elif method == "shutdown":
                send(id=request, result=None)
            elif method == "exit":
                clean_exit = True
                break
            elif method and request is not None:
                send(id=request, result=None)
finally:
    # Pipe EOF from a dead host must not conceal a missing process-group kill.
    if launcher and clean_exit:
        try:
            os.kill(metadata["grandchild_pid"], signal.SIGTERM)
        except ProcessLookupError:
            pass
        launcher.wait()
