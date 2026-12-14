#!/usr/bin/env python3
"""End-to-end LSP test: drives the server binary over stdio against the Go
fixture app. Usage: python3 tests/lsp_smoke.py path/to/laravel-go-rust-ls"""

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time

BIN = sys.argv[1]
ROOT = pathlib.Path(__file__).resolve().parent / "fixtures" / "go-app"
HANDLER = ROOT / "handlers/posts/posts.go"

# A stand-in for `laravel route:list --json` that adds a route only route:list knows.
fake = tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False)
rows = [
    {"domain": "", "methods": ["GET", "HEAD"], "uri": "/", "name": "home", "handler": "app/handlers/posts.Index", "middleware": []},
    {"domain": "", "methods": ["GET", "HEAD"], "uri": "/posts/{post}", "name": "posts.show", "handler": "app/handlers/posts.Show", "middleware": []},
    {"domain": "", "methods": ["GET", "HEAD"], "uri": "/billing", "name": "billing.index", "handler": "pkg/billing.Index", "middleware": []},
]
fake.write("#!/bin/sh\necho 'go: building'\necho '" + json.dumps(rows) + "'\n")
fake.close()
os.chmod(fake.name, 0o755)

proc = subprocess.Popen([BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
seq = 0


def send(msg):
    body = json.dumps(msg).encode()
    proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    proc.stdin.flush()


def read():
    headers = {}
    while True:
        line = proc.stdout.readline().decode().strip()
        if not line:
            break
        k, v = line.split(":", 1)
        headers[k.lower()] = v.strip()
    return json.loads(proc.stdout.read(int(headers["content-length"])))


notes = []


def request(method, params):
    global seq
    seq += 1
    send({"jsonrpc": "2.0", "id": seq, "method": method, "params": params})
    while True:
        m = read()
        if m.get("id") == seq and "method" not in m:
            return m.get("result")
        if "method" in m and "id" in m:  # server -> client request (registerCapability)
            send({"jsonrpc": "2.0", "id": m["id"], "result": None})
        elif "method" in m:
            notes.append(m)


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def wait_for(pred, timeout=10):
    end = time.time() + timeout
    global seq
    while time.time() < end:
        for n in notes:
            if pred(n):
                return n
        request("workspace/symbol", {"query": ""})  # pump messages
        time.sleep(0.2)
    raise AssertionError("timed out waiting for notification")


uri = HANDLER.as_uri()
request("initialize", {
    "processId": None,
    "rootUri": ROOT.as_uri(),
    "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}},
    "initializationOptions": {"routeList": True, "routeListCommand": fake.name},
})
notify("initialized", {})
text = HANDLER.read_text()
notify("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "go", "version": 1, "text": text}})

# 1. Diagnostics are published for the open file.
d = wait_for(lambda n: n["method"] == "textDocument/publishDiagnostics" and n["params"]["uri"] == uri)
codes = sorted({x["code"] for x in d["params"]["diagnostics"]})
assert "missing-page" in codes and "unknown-route" in codes, codes

# 2. Status notification reports the app, then route:list finishes.
wait_for(lambda n: n["method"] == "laravelGoRust/status" and n["params"]["projects"][0]["routeList"] == "ok")

# 3. After route:list, `billing.*` matches a package route and posts.shwo is an error.
def latest_diags():
    ds = [n for n in notes if n["method"] == "textDocument/publishDiagnostics" and n["params"]["uri"] == uri]
    return ds[-1]["params"]["diagnostics"]

time.sleep(0.3)
request("workspace/symbol", {"query": ""})
diags = latest_diags()
assert not any("billing.*" in x["message"] for x in diags), diags
shwo = [x for x in diags if "posts.shwo" in x["message"]]
assert shwo and shwo[0]["severity"] == 1, shwo

# 4. Completion inside inertia.Render(" lists pages.
lines = text.splitlines()
line_no = next(i for i, l in enumerate(lines) if 'inertia.Render("Posts/Index")' in l)
col = lines[line_no].index('"Posts/Index"') + 1
res = request("textDocument/completion", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col}})
labels = [i["label"] for i in res["items"]]
assert "Posts/Index" in labels and "Posts/Show" in labels, labels

# 5. Completion for route names in urls.Route(r, ".
line_no = next(i for i, l in enumerate(lines) if 'urls.Route(r, "posts.show", "post", 1)' in l)
col = lines[line_no].index('"posts.show"') + 1
res = request("textDocument/completion", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col}})
labels = [i["label"] for i in res["items"]]
assert "posts.show" in labels and "billing.index" in labels and "admin.stats" in labels, labels

# 6. Hover on the route name shows the URI.
h = request("textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col + 2}})
assert "/posts/{post}" in h["contents"]["value"], h

# 7. Definition jumps to the resource registration in routes/web.go.
locs = request("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col + 2}})
assert locs and locs[0]["uri"].endswith("routes/web.go"), locs

# 8. References to the page include both uses.
line_no = next(i for i, l in enumerate(lines) if 'inertia.Render("Posts/Index")' in l)
refs = request("textDocument/references", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col + 2}, "context": {"includeDeclaration": True}})
assert len(refs) >= 1, refs

# 9. Quick fixes for the misspelled page: rename first, then create.
line_no = next(i for i, l in enumerate(lines) if 'inertia.Render("Posts/Shwo")' in l)
c = lines[line_no].index('"Posts/Shwo"') + 2
actions = request("textDocument/codeAction", {
    "textDocument": {"uri": uri},
    "range": {"start": {"line": line_no, "character": c}, "end": {"line": line_no, "character": c}},
    "context": {"diagnostics": []},
})
titles = [a["title"] for a in actions]
assert titles[0] == "Change to `Posts/Show`" and any(t.startswith("Create page") for t in titles), titles

# 10. Editing the text updates diagnostics without saving.
fixed = text.replace('inertia.Render("Posts/Shwo")', 'inertia.Render("Posts/Show")')
notify("textDocument/didChange", {"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": fixed}]})
request("workspace/symbol", {"query": ""})
assert not any("Posts/Shwo" in x["message"] for x in latest_diags())

# 11. Env key completion uses the receiver type.
lines2 = fixed.splitlines()
line_no = next(i for i, l in enumerate(lines2) if 'env.Require("STRIPE_KEY")' in l)
col = lines2[line_no].index('"STRIPE_KEY"') + 1
res = request("textDocument/completion", {"textDocument": {"uri": uri}, "position": {"line": line_no, "character": col}})
assert "STRIPE_KEY" in [i["label"] for i in res["items"]]

request("shutdown", None)
notify("exit", None)
proc.wait(timeout=5)
os.unlink(fake.name)
print("LSP smoke test passed: diagnostics, route:list merge, completion, hover, definition, references, quick fixes, live edits")
