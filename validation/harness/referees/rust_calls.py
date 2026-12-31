#!/usr/bin/env python3
"""Calls of a Rust project as rust-analyzer binds them, in the form of `score.py`. usage: rust_calls.py <repository> <out.json> [part of a path...]

rust-analyzer sees the crates of the project and the standard library alone: in a copy, the manifests lose every other dependency, so nothing is
downloaded and no build script or macro of another crate runs. What it then cannot bind is not judged. The repository is only read.
Needs `rustup component add rust-analyzer rust-src` and `pip install tomli_w`."""
import json, os, re, shutil, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from bench_linux_systems_callgraph import Lsp, Text, identifiers, spots

import tomli_w

given, out, parts = Path(sys.argv[1]).resolve(), Path(sys.argv[2]), sys.argv[3:]
root = Path(tempfile.mkdtemp(prefix="rust-calls-")).resolve() / given.name
shutil.copytree(given, root, symlinks=True)
KINDS = ("dependencies", "dev-dependencies", "build-dependencies")


def own(table, shared):
    """Dependencies on crates of the project itself."""
    keep = lambda name, how: isinstance(how, dict) and ("path" in how or how.get("workspace") and name in shared)
    return {name: {k: v for k, v in how.items() if k in ("path", "workspace", "package", "optional")} for name, how in table.items() if keep(name, how)}


manifests = {path: tomllib.loads(path.read_text()) for path in root.rglob("Cargo.toml") if "target" not in path.parts}
shared = {}
for manifest in manifests.values():
    if "workspace" in manifest:
        manifest["workspace"]["dependencies"] = own(manifest["workspace"].get("dependencies", {}), {})
        shared |= manifest["workspace"]["dependencies"]
for path, manifest in manifests.items():
    names = set()
    for table in [manifest, *manifest.get("target", {}).values()]:
        for kind in KINDS:
            if kind in table:
                table[kind] = own(table[kind], shared)
                names |= set(table[kind])
    features = manifest.get("features", {})
    for name, wants in features.items():
        features[name] = [w for w in wants if w in features or w.removeprefix("dep:").split("/")[0].rstrip("?") in names]
    manifest.pop("patch", None)
    path.write_text(tomli_w.dumps(manifest))
(root / "Cargo.lock").unlink(missing_ok=True)
toolchain = subprocess.run(["rustup", "show", "active-toolchain"], capture_output=True, text=True).stdout.split()[0]
env = dict(os.environ, CARGO_NET_OFFLINE="true", RUSTUP_TOOLCHAIN=toolchain)
options = {"cargo": {"features": "all", "buildScripts": {"enable": False}, "allTargets": True}, "procMacro": {"enable": False}, "checkOnSave": False,
           "cachePriming": {"enable": False}, "files": {"watcher": "client"}}
client = Lsp(["rust-analyzer"], root, "rust", env)
client.settings = options
client.call("initialize", {"processId": os.getpid(), "rootUri": root.as_uri(), "workspaceFolders": [{"uri": root.as_uri(), "name": "project"}],
                           "initializationOptions": options, "capabilities": {"window": {"workDoneProgress": True}, "workspace": {"configuration": True},
                           "textDocument": {"definition": {"linkSupport": True}}, "experimental": {"serverStatusNotification": True}}})
client._send({"method": "initialized", "params": {}})
start, calm = time.time(), 0
while calm < 6 and time.time() - start < 300:
    time.sleep(0.5)
    calm = calm + 1 if client.status and client.status[-1].get("quiescent") and not client.progress_open else 0
listed = subprocess.run(["git", "ls-files", "-z"], cwd=root, capture_output=True, text=True).stdout.split("\0")
files = [f for f in listed if f.endswith(".rs") and (root / f).is_file() and not (root / f).is_symlink() and (not parts or any(p in f for p in parts))]
# Variants of the language, and words before a bracket that open an expression or a type: `return (a, b)`, `f: fn(u8)`.
NO_CALLS = {"Some", "Ok", "Err", "None", "Self", "return", "fn", "in", "if", "match", "while", "for", "move", "break", "else", "let", "mut", "ref", "as", "dyn",
            "impl", "where", "unsafe", "loop", "await", "yield", "crate", "pub", "extern", "box", "const", "static"}
asked = []
for file in files:
    text = Text(root / file)
    for offset, name, call, macro in identifiers(text.s, "rust"):
        line, column = text.pos(offset)
        before = text.s[text.starts[line]:offset]
        if re.match(r"\s*#!?\[", before):  # `#[arg(long)]` is an attribute.
            continue
        if call and not macro and not before.rstrip().endswith("fn") and name not in NO_CALLS:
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
    # Tuple structs and variants are named like calls and are no functions.
    row = ((root / inside).read_text(errors="replace").split("\n")[found[0][1] - 1]) if inside else ""
    if inside and "fn " not in row:
        sites.append([file, line + 1, name, "?", None])
        continue
    sites.append([file, line + 1, name, [inside, found[0][1]] if inside else "library", None])
out.write_text(json.dumps({"files": files, "sites": sites}))
sys.stdout.reconfigure(line_buffering=True)
print(root.name, len(files), "files", len(sites), "calls,", sum(isinstance(s[3], list) for s in sites), "of them in the project;", unknown, "not bound by rust-analyzer")
client.close()
shutil.rmtree(root.parent, ignore_errors=True)
os._exit(0)
