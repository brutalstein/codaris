#!/usr/bin/env python3
"""Calls of a Go project as gopls binds them, in the form of `score.py`. usage: go_calls.py <repository> <out.json> [gopls]

Works on a copy. gopls sees the project and the standard library alone: no module is downloaded (`GOPROXY=off`), and what it then cannot bind is
not judged. Needs `go install golang.org/x/tools/gopls@latest`."""
import json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from bench_linux_systems_callgraph import Lsp, Text, identifiers, spots

given, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2])
gopls = sys.argv[3] if len(sys.argv) > 3 else "gopls"
root = Path(tempfile.mkdtemp(prefix="go-calls-")).resolve() / given.name
shutil.copytree(given, root, symlinks=True)
listed = subprocess.run(["git", "ls-files", "-z"], cwd=root, capture_output=True, text=True).stdout.split("\0")
files = [f for f in listed if f.endswith(".go") and "/testdata/" not in "/" + f and (root / f).is_file() and not (root / f).is_symlink()]
env = dict(os.environ, GOTOOLCHAIN="local", GOPROXY="off", GOFLAGS="-mod=mod -e", GOMAXPROCS="3")
options = {"symbolScope": "workspace"}
client = Lsp([gopls], root, "go", env)
client.settings = options
client.call("initialize", {"processId": os.getpid(), "rootUri": root.as_uri(), "workspaceFolders": [{"uri": root.as_uri(), "name": "project"}],
                           "initializationOptions": options, "capabilities": {"window": {"workDoneProgress": True}, "workspace": {"configuration": True},
                           "textDocument": {"definition": {"linkSupport": True}}}})
client._send({"method": "initialized", "params": {}})
start = time.time()
time.sleep(3)
while client.progress_open and time.time() - start < 300:
    time.sleep(0.5)
texts = {f: Text(root / f) for f in files}
for file in files:
    body = (root / file).read_bytes().decode("utf-8", "replace")
    client._send({"method": "textDocument/didOpen", "params": {"textDocument": {"uri": client.uri(file), "languageId": "go", "version": 1, "text": body}}})
asked = []
for file, text in texts.items():
    for offset, name, call, _ in identifiers(text.s, "go"):
        line, column = text.pos(offset)
        before = text.s[text.starts[line]:offset]
        if call and not before.lstrip().startswith("func ") and name != "func":
            asked.append((file, line, column, name))
answers = client.many([("textDocument/definition", {"textDocument": {"uri": client.uri(f)}, "position": {"line": l, "character": c}}) for f, l, c, _ in asked])
sites, unknown = [], 0
for (file, line, _, name), answer in zip(asked, answers):
    found = spots(answer.get("result"))
    if len(found) != 1:
        unknown += 1
        sites.append([file, line + 1, name, "?", None])
        continue
    inside = client.rel(found[0][0])
    if inside:
        row = (root / inside).read_text(errors="replace").split("\n")[found[0][1] - 1].strip()
        # Conversions, variables that hold a function and methods of interfaces are left out: tools differ in what they show for them.
        if not row.startswith("func "):
            sites.append([file, line + 1, name, "?", None])
            continue
    sites.append([file, line + 1, name, [inside, found[0][1]] if inside else "library", None])
out.write_text(json.dumps({"files": files, "sites": sites}))
sys.stdout.reconfigure(line_buffering=True)
print(root.name, len(files), "files", len(sites), "calls,", sum(isinstance(s[3], list) for s in sites), "of them in the project;", unknown, "not bound by gopls")
client.close()
shutil.rmtree(root.parent, ignore_errors=True)
os._exit(0)
