#!/usr/bin/env python3
"""LSP test against the Rust fixture: template route() completion, hover,
definition into the handler, and env attribute keys."""
import json, pathlib, subprocess, sys

BIN = sys.argv[1]
ROOT = pathlib.Path(__file__).resolve().parent / "fixtures" / "rust-app"
VIEW = ROOT / "resources/views/posts/stats.html"
SERVICES = ROOT / "src/config/services.rs"
proc = subprocess.Popen([BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
seq = 0

def send(m):
    b = json.dumps(m).encode(); proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(b) + b); proc.stdin.flush()

def read():
    h = {}
    while True:
        line = proc.stdout.readline().decode().strip()
        if not line: break
        k, v = line.split(":", 1); h[k.lower()] = v.strip()
    return json.loads(proc.stdout.read(int(h["content-length"])))

def request(method, params):
    global seq
    seq += 1; send({"jsonrpc": "2.0", "id": seq, "method": method, "params": params})
    while True:
        m = read()
        if m.get("id") == seq and "method" not in m: return m.get("result")

request("initialize", {"processId": None, "rootUri": ROOT.as_uri(), "capabilities": {}, "initializationOptions": {"routeList": False}})
send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
text = VIEW.read_text(); uri = VIEW.as_uri()
send({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "html", "version": 1, "text": text}}})
lines = text.splitlines()
ln = next(i for i, l in enumerate(lines) if 'route("posts::show"' in l)
col = lines[ln].index('"posts::show"') + 1
res = request("textDocument/completion", {"textDocument": {"uri": uri}, "position": {"line": ln, "character": col}})
labels = [i["label"] for i in res["items"]]
assert {"index", "show", "stats"} <= set(labels) or {"posts::index", "posts::show", "posts::stats"} <= set(labels), labels
h = request("textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": ln, "character": col + 3}})
assert "app::http::handlers::posts::show" in h["contents"]["value"] and "/posts/{post}" in h["contents"]["value"], h
locs = request("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": ln, "character": col + 3}})
assert locs and locs[0]["uri"].endswith("src/http/handlers/posts.rs") and locs[0]["range"]["start"]["line"] == 7, locs
stext = SERVICES.read_text(); suri = SERVICES.as_uri()
send({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": suri, "languageId": "rust", "version": 1, "text": stext}}})
sl = stext.splitlines()
ln = next(i for i, l in enumerate(sl) if 'env.get("SESSION_LIFETIME")' in l)
col = sl[ln].index('"SESSION_LIFETIME"') + 1
res = request("textDocument/completion", {"textDocument": {"uri": suri}, "position": {"line": ln, "character": col}})
assert "SESSION_LIFETIME" in [i["label"] for i in res["items"]]
h = request("textDocument/hover", {"textDocument": {"uri": suri}, "position": {"line": ln, "character": col + 2}})
assert "= `120`" in h["contents"]["value"], h
request("shutdown", None); send({"jsonrpc": "2.0", "method": "exit", "params": None}); proc.wait(timeout=5)
print("Rust LSP smoke test passed: template route() completion, hover, definition, env completion and hover")
