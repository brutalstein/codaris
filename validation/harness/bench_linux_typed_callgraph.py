#!/usr/bin/env python3
"""Independent typed call-graph benchmark (TypeScript + Python), Linux.

Truth comes only from the TypeScript 7 compiler API and from pyright definitions per call
site.  Tools: codaris (warm MCP), codegraph, codebase-memory-mcp, repowise, graphify, rg -w.
Tasks: (a) callers of 40 definitions, (b) callees of 20, (c) 25 call paths of 2-4 hops,
(d) latency of the callers query in a separate pass.

    export BENCH_ROOT=<scratch root>            # holds bin/ tools/ repos/ heldout/ state/ sealed/
    python bench_linux_typed_callgraph.py oracle            # truth + seeded questions (cached)
    python bench_linux_typed_callgraph.py index             # rivals' indexes (cached)
    python bench_linux_typed_callgraph.py answer --tools codaris --codaris PATH --label NAME
    flock -x $BENCH_ROOT/cpu.lock python ... latency --tools codaris --codaris PATH --label NAME
    python bench_linux_typed_callgraph.py score --label NAME --out DIR

Rival answers, truth and rival latencies are cached under state/typed_callgraph, so a new
codaris build only needs `answer`, `latency` and `score` with another --codaris/--label.
Held-out per-question output is written only below sealed/typed_callgraph.
"""
from __future__ import annotations

import argparse
import ast
from collections import Counter, defaultdict, deque
import json
import os
from pathlib import Path
import queue
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from urllib.parse import unquote, urlparse

ROOT = Path(os.environ.get("BENCH_ROOT", ".")).resolve()
WORK = ROOT / "state" / "typed_callgraph"
SEALED = ROOT / "sealed" / "typed_callgraph"
SEED = 20261229
DEV = ["requests", "fastapi", "hono", "zod", "xstate"]
HELD = ["click", "httpx", "zustand", "pinia"]
PY = {"requests", "fastapi", "click", "httpx"}
RIVALS = ["codegraph", "cbm", "repowise", "graphify", "rg"]
N_CALLERS, N_CALLEES, N_PATHS, BOOT = 40, 20, 25, 2000
TS_OPTS = {
    "hono": {"types": ["vitest/globals"], "paths": {"hono": ["./src/index.ts"], "hono/*": ["./src/*.ts", "./src/*.tsx", "./src/*/index.ts", "./src/*/index.tsx",
                       "./src/middleware/*/index.ts", "./src/middleware/*/index.tsx", "./src/helper/*/index.ts", "./src/adapter/*/index.ts", "./src/preset/*.ts"]}},
    "zod": {"customConditions": ["@zod/source"]},
    "xstate": {"types": ["vitest/globals"]},
    "zustand": {"paths": {"zustand": ["./src/index.ts"], "zustand/*": ["./src/*.ts"]}},
    "pinia": {"paths": {"@pinia/*": ["./packages/*/src"], "pinia": ["./packages/pinia/src"]}},
}
QUIET = {"CODEGRAPH_TELEMETRY": "0", "CODEGRAPH_NO_DAEMON": "1", "CODEGRAPH_NO_UPDATE_CHECK": "1", "REPOWISE_TELEMETRY_DISABLED": "1",
         "DO_NOT_TRACK": "1", "REPOWISE_OFFLINE": "1", "REPOWISE_SKIP_EDITOR_SETUP": "1"}


def src(repo: str) -> Path:
    return WORK / "src" / repo


def truth_dir(repo: str) -> Path:
    d = (SEALED if repo in HELD else WORK) / "truth"
    d.mkdir(parents=True, exist_ok=True)
    return d


def ans_dir(repo: str) -> Path:
    d = (SEALED if repo in HELD else WORK) / "answers"
    d.mkdir(parents=True, exist_ok=True)
    return d


def env_for(name: str, **more: str) -> dict[str, str]:
    home = WORK / "home" / name
    home.mkdir(parents=True, exist_ok=True)
    return {**os.environ, **QUIET, "HOME": str(home), "XDG_DATA_HOME": str(home / "data"), "XDG_CACHE_HOME": str(home / "cache"),
            "XDG_CONFIG_HOME": str(home / "config"), "XDG_STATE_HOME": str(home / "state"), **more}


def tracked(repo: str) -> list[str]:
    out = subprocess.run(["git", "-C", str(src(repo)), "ls-files"], capture_output=True, text=True, check=True).stdout.splitlines()
    pat = r"\.py$" if repo in PY else r"\.(ts|tsx|mts|cts)$"
    return sorted(f for f in out if re.search(pat, f) and not re.search(r"\.d\.[mc]?ts$", f) and (src(repo) / f).is_file())


def is_source(path: str) -> bool:
    """Definitions are sampled from product code; callers may be anywhere."""
    parts = path.lower().split("/")
    if any(p in {"tests", "test", "__tests__", "testing", "examples", "example", "docs", "docs_src", "templates", "scripts", "bench", "benchmarks",
                 "perf-measures", "runtime-tests", "test-dts", "playground", "online-playground", "integration", "treeshake", "tsc", "resolution",
                 "docs-v3", "fixtures", "build"} for p in parts[:-1]):
        return False
    return not re.search(r"(^test_|_test\.py$|^conftest\.py$|\.(test|spec|test-d|bench)\.)", parts[-1])


# ------------------------------------------------------------------ oracles

TS_ORACLE = r"""import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
const [, , tsDir, repoArg, listFile, optFile, out] = process.argv;
const imp = (p) => import(pathToFileURL(path.join(tsDir, p)).href);
const { API, SymbolFlags, ScriptTarget, ModuleKind, ModuleResolutionKind, JsxEmit } = await imp("dist/api/sync/api.js");
const { SyntaxKind: K } = await imp("dist/ast/index.js");
const repo = fs.realpathSync(repoArg);
const extra = JSON.parse(fs.readFileSync(optFile, "utf8"));
const files = fs.readFileSync(listFile, "utf8").split("\n").filter(Boolean);
const relSet = new Set(files);
const relOf = (p) => { const r = path.relative(repo, p); return relSet.has(r) ? r : null; };
const FN = new Set([K.ArrowFunction, K.FunctionExpression]);
const isFn = (n) => !!n && FN.has(n.kind);
const strip = (n) => { while (n && [K.ParenthesizedExpression, K.AsExpression, K.SatisfiesExpression, K.NonNullExpression, K.TypeAssertionExpression].includes(n.kind)) n = n.expression; return n; };
const lineOf = (sf, pos) => sf.getLineAndCharacterOfPosition(pos).line + 1;
const txt = (sf, n) => (n.text !== undefined && n.kind === K.Identifier ? n.text : n.getText(sf)).replace(/^['"]|['"]$/g, "").slice(0, 80);
// A named definition: {n: node carrying the span, name: name node or null, kind, body, weak}
function defOf(n) {
  switch (n.kind) {
    case K.FunctionDeclaration: return { name: n.name, kind: "function", body: !!n.body };
    case K.MethodDeclaration: return { name: n.name, kind: "method", body: !!n.body, weak: n.parent?.kind === K.ObjectLiteralExpression };
    case K.GetAccessor: case K.SetAccessor: return { name: n.name, kind: "accessor", body: !!n.body };
    case K.Constructor: return { name: null, kind: "ctor", body: !!n.body };
    case K.ClassDeclaration: case K.ClassExpression: return { name: n.name ?? (n.parent?.kind === K.VariableDeclaration ? n.parent.name : null), kind: "class", body: true };
    case K.VariableDeclaration: return isFn(strip(n.initializer)) && n.name.kind === K.Identifier ? { name: n.name, kind: "function", body: true } : null;
    case K.PropertyAssignment: return isFn(strip(n.initializer)) ? { name: n.name, kind: "method", body: true, weak: true } : null;
    case K.PropertyDeclaration: return isFn(strip(n.initializer)) ? { name: n.name, kind: "method", body: true } : null;
    case K.BinaryExpression: return n.operatorToken?.kind === K.EqualsToken && isFn(strip(n.right)) && [K.PropertyAccessExpression, K.Identifier].includes(n.left.kind)
      ? { name: n.left.kind === K.Identifier ? n.left : n.left.name, kind: "method", body: true, weak: true } : null;
    default: return null;
  }
}
const nameLine = (sf, n, d) => lineOf(sf, (d.name ?? n).getStart(sf));
const IFACE = new Set([K.MethodSignature, K.PropertySignature, K.CallSignature, K.ConstructSignature, K.FunctionType, K.InterfaceDeclaration, K.TypeAliasDeclaration]);

const api = new API({ cwd: repo });
const result = { compiler: "typescript " + JSON.parse(fs.readFileSync(path.join(tsDir, "package.json"), "utf8")).version, files: {}, decls: {}, bases: {}, errors: [] };
try {
  const opts = { noEmit: true, allowJs: false, skipLibCheck: true, target: ScriptTarget.ESNext, module: ModuleKind.ESNext,
    moduleResolution: ModuleResolutionKind.Bundler, strict: true, jsx: JsxEmit.Preserve, esModuleInterop: true, allowImportingTsExtensions: true,
    resolveJsonModule: true, experimentalDecorators: true, types: [], ...extra };
  const prog = api.createProgram(files.map((f) => path.join(repo, f)), opts);
  const checker = prog.getProject().checker;
  const cache = new Map();
  const real = (s) => { if (!s || !(s.flags & SymbolFlags.Alias)) return s; if (!cache.has(s.id)) { let r = s; try { r = checker.getAliasedSymbol(s) ?? s; } catch {} cache.set(s.id, r); } return cache.get(s.id); };
  const hcache = new Map();
  // declaration handle -> {file,line,kind,body,name} | "external" | null
  function look(h) {
    const key = h.path + ":" + h.index;
    if (hcache.has(key)) return hcache.get(key);
    let r = null;
    const rel = relOf(h.path);
    if (!rel) r = "external";
    else {
      const n = h.resolve();
      if (n) {
        const sf = n.getSourceFile();
        let host = n, d = defOf(n);
        if (!d && isFn(n)) { let p = n.parent; while (p && strip(p) === n) p = p.parent; if (p && defOf(p)) { host = p; d = defOf(p); } }
        if (d && d.kind === "ctor") { host = n.parent; d = defOf(host); }
        if (d) r = { file: rel, line: nameLine(sf, host, d), kind: d.kind, body: d.body && !(n.modifiers ?? []).some?.((m) => m.kind === K.AbstractKeyword || m.kind === K.DeclareKeyword), name: d.name ? txt(sf, d.name) : "" };
        else r = { file: rel, line: lineOf(sf, n.getStart(sf)), kind: IFACE.has(n.kind) ? "iface" : n.kind === K.Parameter ? "param" : "variable", body: false, name: "" };
      }
    }
    hcache.set(key, r);
    return r;
  }
  function targets(sym) {
    sym = real(sym);
    const hs = sym?.declarations ?? [];
    if (!hs.length) return { status: "unknown" };
    const got = hs.map(look).filter(Boolean);
    let inside = got.filter((x) => x !== "external");
    if (!inside.length) return { status: got.length ? "external" : "unknown" };
    const bodies = inside.filter((x) => x.body);
    if (bodies.length) inside = bodies;
    const seen = new Set();
    inside = inside.filter((x) => { const k = x.file + ":" + x.line; if (seen.has(k)) return false; seen.add(k); return true; });
    const hard = inside.filter((x) => x.body);
    if (hard.length) return { status: "hard", targets: hard.map((x) => [x.file, x.line, x.kind]) };
    return { status: inside.some((x) => x.kind === "iface" || ["method", "function", "accessor"].includes(x.kind)) ? "iface" : "value", targets: inside.map((x) => [x.file, x.line, x.kind]) };
  }
  for (const rel of files) {
    const sf = prog.getSourceFile(path.join(repo, rel));
    if (!sf) { result.errors.push("no source file " + rel); continue; }
    const decls = [], sites = [], heritage = [];
    const callee = (e) => { e = strip(e); return !e ? null : e.kind === K.Identifier ? e : e.kind === K.PropertyAccessExpression ? e.name : null; };
    const add = (node, call, kind, chain, alt) => sites.push({ node, call, kind, chain, alt, name: txt(sf, node), line: lineOf(sf, node.getStart(sf)), start: lineOf(sf, call.getStart(sf)) });
    (function walk(n, chain, owner) {
      const d = defOf(n);
      let inner = chain, own = owner;
      if (d) {
        const line = nameLine(sf, n, d);
        const nm = d.kind === "ctor" ? "constructor" : d.name ? txt(sf, d.name) : "";
        const rec = { name: nm, qual: owner ? owner + "." + nm : nm, line, start: lineOf(sf, n.getStart(sf)), end: lineOf(sf, n.end), kind: d.kind, body: d.body, weak: !!d.weak, owner };
        if ([K.PropertyDeclaration, K.MethodDeclaration].includes(n.kind) && !d.weak) for (const c of [n.parent]) rec.cls = nameLine(sf, c, defOf(c) ?? { name: null });
        decls.push(rec);
        inner = [[line, d.kind, !!d.weak], ...chain];
        if (d.kind === "class") own = nm;
        else if (n.kind !== K.PropertyAssignment && n.kind !== K.BinaryExpression) own = "";
        if (d.kind === "class") for (const hc of n.heritageClauses ?? []) for (const t of hc.types ?? []) { const c = callee(t.expression); if (c) heritage.push({ cls: line, node: c }); }
      } else if (n.kind === K.VariableDeclaration && n.initializer && strip(n.initializer)?.kind === K.ObjectLiteralExpression && n.name.kind === K.Identifier) own = n.name.text;
      if (n.kind === K.CallExpression || n.kind === K.NewExpression) {
        const c = callee(n.expression);
        if (c) {
          add(c, n, n.kind === K.NewExpression ? "new" : "call", chain);
          const e = strip(n.expression);
          if (e.kind === K.PropertyAccessExpression && ["call", "apply", "bind"].includes(e.name.text)) { const r = callee(e.expression); if (r) add(r, n, "soft", chain); }
        } else if (n.expression.kind === K.SuperKeyword) {
          let c2 = n.parent; while (c2 && ![K.ClassDeclaration, K.ClassExpression].includes(c2.kind)) c2 = c2.parent;
          const t = c2?.heritageClauses?.flatMap?.((h) => (h.token === K.ExtendsKeyword ? [...h.types] : []))?.[0]; const r = t && callee(t.expression);
          if (r) sites.push({ node: r, call: n, kind: "soft", chain, name: txt(sf, r), line: lineOf(sf, n.getStart(sf)), start: lineOf(sf, n.getStart(sf)) });
        }
      } else if (n.kind === K.TaggedTemplateExpression) { const c = callee(n.tag); if (c) add(c, n, "tag", chain); }
      else if (n.kind === K.JsxOpeningElement || n.kind === K.JsxSelfClosingElement) { const c = callee(n.tagName); if (c) add(c, n, "soft", chain); }
      else if (n.kind === K.Decorator && n.expression.kind !== K.CallExpression) { const c = callee(n.expression); if (c) add(c, n, "call", chain); }
      n.forEachChild((c) => { walk(c, inner, own); });
    })(sf, [], "");
    const nodes = [...sites.map((s) => s.node), ...heritage.map((h) => h.node)];
    const syms = nodes.length ? checker.getSymbolAtLocation(nodes) : [];
    result.decls[rel] = decls;
    result.files[rel] = sites.map((s, i) => {
      const { node, call, ...o } = s;
      const t = targets(syms[i]);
      const r = { ...o, ...t };
      if (t.status === "value" || (t.status === "iface" && s.kind !== "soft")) {
        try { const sd = checker.getResolvedSignature(call)?.declaration; const v = sd && look(sd); if (v && v !== "external" && v.body && v.name) r.via = [[v.file, v.line, v.kind]]; } catch {}
      }
      return r;
    });
    heritage.forEach((h, i) => { const t = targets(syms[sites.length + i]); for (const x of t.targets ?? []) (result.bases[rel + ":" + h.cls] ??= []).push(x[0] + ":" + x[1]); });
  }
} finally { api.close(); }
fs.writeFileSync(out, JSON.stringify(result));
"""


class Pyright:
    def __init__(self, repo: Path, python: Path, extra: list[str]):
        exe = ROOT / "tools/npm/node_modules/.bin/pyright-langserver"
        self.proc = subprocess.Popen([str(exe), "--stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=repo, env=env_for("pyright"))
        self.settings = {"python": {"pythonPath": str(python), "analysis": {"extraPaths": extra, "diagnosticMode": "openFilesOnly", "typeCheckingMode": "off",
                         "autoSearchPaths": True, "useLibraryCodeForTypes": True, "indexing": False}}, "pyright": {}}
        self.box: queue.Queue = queue.Queue()
        self.n = 0
        threading.Thread(target=self._read, daemon=True).start()
        self.ask("initialize", {"processId": os.getpid(), "rootUri": repo.as_uri(), "workspaceFolders": [{"uri": repo.as_uri(), "name": repo.name}],
                 "capabilities": {"workspace": {"configuration": True, "workspaceFolders": True}, "textDocument": {"definition": {"linkSupport": False}}}})
        self.wait(1)
        self.tell("initialized", {})
        self.tell("workspace/didChangeConfiguration", {"settings": self.settings})

    def _write(self, msg: dict) -> None:
        body = json.dumps({"jsonrpc": "2.0", **msg}).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def ask(self, method: str, params: dict) -> int:
        self.n += 1
        self._write({"id": self.n, "method": method, "params": params})
        return self.n

    def tell(self, method: str, params: dict) -> None:
        self._write({"method": method, "params": params})

    def _read(self) -> None:
        f = self.proc.stdout
        while True:
            size = 0
            while (line := f.readline()) not in (b"\r\n", b"\n", b""):
                if line.lower().startswith(b"content-length:"):
                    size = int(line.split(b":")[1])
            if not size:
                self.box.put(None)
                return
            msg = json.loads(f.read(size))
            if "method" in msg and "id" in msg:
                res = None
                if msg["method"] == "workspace/configuration":
                    res = []
                    for item in msg["params"]["items"]:
                        at = self.settings
                        for part in (item.get("section") or "").split("."):
                            at = at.get(part, {}) if isinstance(at, dict) else {}
                        res.append(at)
                self._write({"id": msg["id"], "result": res})
            elif "id" in msg:
                self.box.put(msg)

    def wait(self, count: int) -> dict[int, object]:
        out = {}
        for _ in range(count):
            msg = self.box.get(timeout=300)
            if msg is None:
                raise RuntimeError("pyright stopped")
            out[msg["id"]] = msg.get("result") if "error" not in msg else {"error": msg["error"]}
        return out

    def close(self) -> None:
        self.proc.kill()
        self.proc.wait()


def python_oracle(repo: str, files: list[str]) -> dict:
    root = src(repo).resolve()
    texts, trees, decls, by_line, assigns = {}, {}, {}, {}, {}
    result: dict = {"compiler": "pyright 1.1.414", "files": {}, "decls": decls, "bases": {}, "errors": []}
    base_sites: list[tuple[str, int, ast.expr]] = []
    for rel in files:
        try:
            text = (root / rel).read_text(encoding="utf-8")
            tree = ast.parse(text)
        except (SyntaxError, UnicodeDecodeError) as e:
            result["errors"].append(f"{rel}: {type(e).__name__}")
            continue
        texts[rel], trees[rel], decls[rel], assigns[rel] = text, tree, [], {}

        def visit(node: ast.AST, owner: str, cls: int | None, proto: bool = False) -> None:
            group: dict[str, list[dict]] = defaultdict(list)
            for ch in ast.iter_child_nodes(node):
                if isinstance(ch, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    is_cls = isinstance(ch, ast.ClassDef)
                    decos = [d.attr if isinstance(d, ast.Attribute) else getattr(d, "id", "") for d in ch.decorator_list]
                    kind = "class" if is_cls else "method" if cls else "function"
                    if kind == "method" and any(d in {"property", "cached_property", "setter", "getter", "deleter"} for d in decos):
                        kind = "accessor"
                    rec = {"name": ch.name, "qual": f"{owner}.{ch.name}" if owner else ch.name, "owner": owner, "line": ch.lineno, "kind": kind,
                           "start": min([d.lineno for d in ch.decorator_list] + [ch.lineno]), "end": ch.end_lineno, "body": "overload" not in decos and not proto, "proto": proto, "weak": False}
                    if cls and not is_cls:
                        rec["cls"] = cls
                    decls[rel].append(rec)
                    group[ch.name].append(rec)
                    if is_cls:
                        base_sites.extend((rel, ch.lineno, b) for b in ch.bases)
                    visit(ch, ch.name if is_cls else "", ch.lineno if is_cls else None,
                          is_cls and any("Protocol" in ast.dump(b) for b in ch.bases))
                else:
                    if isinstance(ch, (ast.Assign, ast.AnnAssign)) and isinstance(ch.value, (ast.Name, ast.Attribute)):
                        for t in ch.targets if isinstance(ch, ast.Assign) else [ch.target]:
                            assigns[rel][t.lineno] = ch.value
                    visit(ch, owner, cls, proto)
            for recs in group.values():  # typing.overload signatures stand for the implementation after them
                impl = [r for r in recs if r["body"]]
                for r in recs:
                    if not r["body"] and impl:
                        r["impl"] = impl[-1]["line"]

        visit(tree, "", None)
        by_line[rel] = {d["line"]: d for d in decls[rel]}
    lines = {rel: t.split("\n") for rel, t in texts.items()}
    server = Pyright(root, WORK / "venv" / repo / "bin/python", [str(root / d) for d in ("src",) if (root / d).is_dir()])

    def pos_of(node: ast.expr) -> tuple[int, int, str] | None:
        if isinstance(node, ast.Subscript):
            node = node.value
        if isinstance(node, ast.Name):
            return node.lineno, node.col_offset, node.id
        if isinstance(node, ast.Attribute):
            return node.end_lineno, node.end_col_offset - len(node.attr.encode()), node.attr
        return None

    def u16(rel: str, line: int, col: int) -> int:
        return len(lines[rel][line - 1].encode()[:col].decode("utf-8", "ignore").encode("utf-16-le")) // 2

    def decode(found) -> dict:
        if isinstance(found, dict) and "error" in found:
            result["errors"].append("lsp error")
            return {"status": "unknown"}
        items = [found] if isinstance(found, dict) else found or []
        if not items:
            return {"status": "unknown"}
        hard, value, iface = [], [], []
        for one in items:
            p = Path(unquote(urlparse(one["uri"]).path))
            try:
                rel = p.relative_to(root).as_posix()
            except ValueError:
                continue
            if rel not in texts:
                continue
            line = one["range"]["start"]["line"] + 1
            ch = one["range"]["start"]["character"]
            d = by_line[rel].get(line)
            if d and re.search(r"(def|class)\s+$", lines[rel][line - 1][:ch]):
                if d.get("impl"):
                    d = by_line[rel][d["impl"]]
                t = [rel, d["line"], d["kind"]]
                if d["name"] in {"__init__", "__new__"} and d.get("cls"):
                    t = [rel, d["cls"], "class"]
                if d.get("proto"):
                    iface.append(t)
                elif t not in hard:
                    hard.append(t)
            else:
                value.append([rel, line, "variable"])
        if hard:
            return {"status": "hard", "targets": hard}
        if iface:
            return {"status": "iface", "targets": iface}
        return {"status": "value", "targets": value} if value else {"status": "external"}

    def ask_all(rel: str, wanted: list[tuple[dict, int, int]], put) -> None:
        uri = (root / rel).as_uri()
        server.tell("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": texts[rel]}})
        for i in range(0, len(wanted), 300):
            ids = {server.ask("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": ln - 1, "character": u16(rel, ln, col)}}): o
                   for o, ln, col in wanted[i:i + 300]}
            for k, found in server.wait(len(ids)).items():
                put(ids[k], decode(found))
        server.tell("textDocument/didClose", {"textDocument": {"uri": uri}})

    try:
        for rel, tree in trees.items():
            sites: list[dict] = []
            wanted = []

            def add(node: ast.expr, start: int, kind: str, chain: list, alt: int | None = None) -> None:
                at = pos_of(node)
                if at:
                    s = {"kind": kind, "chain": chain, "name": at[2], "line": at[0], "start": start, "status": "unknown"}
                    if alt:
                        s["alt"] = alt
                    sites.append(s)
                    wanted.append((s, at[0], at[1]))

            def walk(node: ast.AST, chain: list, deco: int | None = None) -> None:
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    inner = [[node.lineno, by_line[rel][node.lineno]["kind"], False], *chain]
                    for d in node.decorator_list:
                        if not isinstance(d, ast.Call):
                            add(d, d.lineno, "call", chain, node.lineno)
                        walk(d, chain, node.lineno)
                    for field, val in ast.iter_fields(node):
                        if field != "decorator_list":
                            outside = field in ("bases", "keywords", "args", "returns", "type_params")
                            for ch in val if isinstance(val, list) else [val]:
                                if isinstance(ch, ast.AST):
                                    walk(ch, chain if outside else inner, node.lineno if outside else None)
                    return
                if isinstance(node, ast.Call):
                    add(node.func, node.lineno, "call", chain, deco)
                for ch in ast.iter_child_nodes(node):
                    walk(ch, chain, deco)

            walk(tree, [])
            ask_all(rel, wanted, lambda s, r: s.update(r))
            result["files"][rel] = sites
        # one more step through `name = other_function` so an alias call is never counted as wrong
        again = defaultdict(list)
        for sites in result["files"].values():
            for s in sites:
                if s["status"] == "value":
                    for t in s["targets"]:
                        v = assigns[t[0]].get(t[1])
                        at = v is not None and pos_of(v)
                        if at:
                            again[t[0]].append((s, at[0], at[1]))
        for rel, wanted in again.items():
            ask_all(rel, wanted, lambda s, r: s.setdefault("via", []).extend(r["targets"] if r["status"] == "hard" else []))
        per = defaultdict(list)
        for rel, cls, b in base_sites:
            at = pos_of(b)
            if at:
                per[rel].append(({"k": f"{rel}:{cls}"}, at[0], at[1]))
        for rel, wanted in per.items():
            ask_all(rel, wanted, lambda o, r: result["bases"].setdefault(o["k"], []).extend(f"{t[0]}:{t[1]}" for t in r.get("targets", [])))
    finally:
        server.close()
    return result


def ts_oracle(repo: str, files: list[str]) -> dict:
    h = WORK / "oracle"
    h.mkdir(parents=True, exist_ok=True)
    (h / "ts_oracle.mjs").write_text(TS_ORACLE)
    (h / f"{repo}.files").write_text("\n".join(files))
    (h / f"{repo}.opts").write_text(json.dumps(TS_OPTS[repo]))
    out = truth_dir(repo) / f"{repo}.raw.json"
    subprocess.run(["node", "--max-old-space-size=6000", str(h / "ts_oracle.mjs"), str(ROOT / "tools/npm/node_modules/typescript"), str(WORK / "dep" / repo),
                    str(h / f"{repo}.files"), str(h / f"{repo}.opts"), str(out)], check=True, timeout=900)
    return json.loads(out.read_text())


# ------------------------------------------------------------------ truth graph

Key = tuple  # (file, line of the name); line 0 is module level
CALLABLE = {"function", "method", "accessor", "ctor"}


class Truth:
    def __init__(self, raw: dict):
        self.decls: dict[Key, dict] = {}
        self.by_file: dict[str, list[dict]] = defaultdict(list)
        self.sites: dict[str, list[dict]] = raw["files"]
        for rel, ds in raw["decls"].items():
            for d in ds:
                d["file"] = rel
                self.decls.setdefault((rel, d["line"]), d)
                self.by_file[rel].append(d)
        for ds in self.by_file.values():  # overload signatures stand for the implementation below them
            for d in ds:
                if not d["body"] and "impl" not in d and d["kind"] in {"function", "method"}:
                    d["impl"] = min((o["line"] for o in ds if o["body"] and o["line"] >= d["line"] and (o["name"], o["owner"]) == (d["name"], d["owner"])), default=d["line"])
        self.bases = {self._k(k): {self._k(v) for v in vs} for k, vs in raw["bases"].items()}
        self.names = Counter(d["name"] for ds in self.by_file.values() for d in ds if d["body"] and d["kind"] in {"function", "method", "class"})
        self.hard_in: dict[Key, dict[Key, set]] = defaultdict(dict)   # target -> {innermost caller: accepted caller keys}
        self.soft_in: dict[Key, set] = defaultdict(set)
        self.out_req: dict[Key, set] = defaultdict(set)
        self.out_opt: dict[Key, set] = defaultdict(set)
        self.out_open: dict[Key, set] = defaultdict(set)              # names whose target the compiler does not know
        self.open_names: dict[str, dict[Key, set]] = defaultdict(lambda: defaultdict(set))
        self.named: dict[str, list] = defaultdict(list)
        for rel, sites in self.sites.items():
            for s in sites:
                levels, inner, accept = self.levels(rel, s)
                hard = s["status"] == "hard" and s["kind"] != "soft"
                if hard:
                    for t in map(self.canon, s["targets"]):
                        self.hard_in[t].setdefault(inner, set()).update(accept)
                        self.named[s["name"]].append((accept, t))
                        if levels:
                            self.out_req[levels[0]].add(t)
                            for lv in levels[1:]:
                                self.out_opt[lv].add(t)
                        if s.get("alt"):
                            self.out_opt[(rel, s["alt"])].add(t)
                else:
                    more = (s.get("targets", []) if s["status"] == "hard" else []) + s.get("via", [])
                    for t in map(self.canon, more):
                        self.soft_in[t] |= accept
                        for lv in accept:
                            self.out_opt[lv].add(t)
                    if s["status"] in {"unknown", "iface"} or s["kind"] == "soft":
                        for lv in accept:
                            self.open_names[s["name"]][lv].add(s["status"])
                            self.out_open[lv].add(s["name"])

    @staticmethod
    def _k(text: str) -> Key:
        f, _, ln = text.rpartition(":")
        return f, int(ln)

    def canon(self, t: list) -> Key:
        d = self.decls.get((t[0], t[1]))
        if d and d["kind"] == "ctor":
            return self.class_of(d) or (t[0], t[1])
        return t[0], t[1]

    def class_of(self, d: dict) -> Key | None:
        if d.get("cls"):
            return d["file"], d["cls"]
        best = [c for c in self.by_file[d["file"]] if c["kind"] == "class" and c["start"] <= d["line"] <= c["end"]]
        return (d["file"], max(best, key=lambda c: c["start"])["line"]) if best else None

    def levels(self, rel: str, s: dict) -> tuple[list[Key], Key, set]:
        chain = s["chain"]
        fns = [(rel, ln) for ln, kind, _ in chain if kind in CALLABLE]
        accept = set(fns)
        if chain and chain[0][1] == "class":
            inner = (rel, chain[0][0])
            accept |= {inner, (rel, 0)}
        else:
            inner = fns[0] if fns else (rel, 0)
        if all(weak for _, kind, weak in chain if kind in CALLABLE):
            accept.add((rel, 0))
        if s.get("alt"):
            accept.add((rel, s["alt"]))
        return fns, inner, accept

    def ancestors(self, cls: Key | None) -> set:
        seen, todo = set(), [cls]
        while todo:
            for b in self.bases.get(todo.pop(), ()):
                if b not in seen:
                    seen.add(b)
                    todo.append(b)
        return seen

    def related(self, a: Key, b: Key) -> bool:
        """a and b are the same-named method (or the classes) of one inheritance line."""
        da, db = self.decls.get(a), self.decls.get(b)
        if not da or not db:
            return False
        if da["kind"] == "class" and db["kind"] == "class":
            return a in self.ancestors(b) or b in self.ancestors(a)
        if da["name"] != db["name"] or "cls" not in da or "cls" not in db:
            return False
        ca, cb = (da["file"], da["cls"]), (db["file"], db["cls"])
        return ca in self.ancestors(cb) or cb in self.ancestors(ca)

    def locate(self, file: str, line: int, name: str, module: bool = False) -> Key | None:
        """Oracle key for a definition a tool named, or None when its file was not compiled."""
        if file not in self.sites:
            return None
        if module or line <= 0:
            return file, 0
        name = re.sub(r"\(\)$", "", name or "").split("::")[-1].split(".")[-1]
        cands = [d for d in self.by_file[file] if (d["name"] == name or (name in {"constructor", "__init__"} and d["kind"] == "ctor")) and d["start"] - 1 <= line <= d["line"] + 1]
        if cands:
            d = min(cands, key=lambda d: abs(d["line"] - line))
            return file, d.get("impl", d["line"])
        inside = [d for d in self.by_file[file] if d["start"] <= line <= d["end"]]
        return (file, min(inside, key=lambda d: (d["end"] - d["start"], -d["line"]))["line"]) if inside else (file, 0)

    def callee_key(self, file: str, line: int, name: str) -> Key | None:
        k = self.locate(file, line, name)
        d = self.decls.get(k) if k else None
        if not d:
            return None
        plain = re.sub(r"\(\)$", "", name or "").split("::")[-1].split(".")[-1]
        if d["kind"] == "ctor" or (d["name"] in {"__init__", "__new__"} and d.get("cls")):
            return self.class_of(d)
        return k if d["name"] == plain else None

    def path_edge(self, a: Key, b: Key) -> str:
        if b in self.out_req[a] or b in self.out_opt[a]:
            return "call"
        da, db = self.decls.get(a), self.decls.get(b)
        if da and db and da["name"] == db["name"] and self.related(a, b):
            return "dispatch"
        if db and (db["name"] in self.out_open[a] or any(self.related(b, t) for t in self.out_req[a] | self.out_opt[a])):
            return "open"
        return "bad"


def spread(rng: random.Random, pools: list[list], n: int) -> list:
    """n items, evenly over the pools, topped up from whichever still has some."""
    for p in pools:
        rng.shuffle(p)
    out = []
    while len(out) < n and any(pools):
        for p in pools:
            if p and len(out) < n:
                out.append(p.pop())
    return out


def questions(repo: str, t: Truth) -> dict:
    rng = random.Random(f"{SEED}:{repo}")

    def q(k: Key) -> dict:
        d = t.decls[k]
        return {"file": k[0], "line": k[1], "name": d["name"], "owner": d["owner"], "kind": d["kind"], "start": d["start"], "end": d["end"], "sigs": sorted({o["line"] for o in t.by_file[k[0]] if not o["body"] and o.get("impl") == k[1] and o["name"] == d["name"]}), "shared": t.names[d["name"]] > 1}

    good = [k for k, d in sorted(t.decls.items()) if d["kind"] in {"function", "method"} and d["body"] and not d["weak"] and is_source(k[0])
            and re.fullmatch(r"#?[A-Za-z_$][\w$]*", d["name"]) and not re.fullmatch(r"__\w+__", d["name"])]
    called = [k for k in good if any(c != k for c in t.hard_in.get(k, {}))]
    calling = [k for k in good if t.out_req.get(k, set()) - {k}]
    shared = lambda k: t.names[t.decls[k]["name"]] > 1
    callers = spread(rng, [[k for k in called if not shared(k)], [k for k in called if shared(k)]], N_CALLERS)
    callees = spread(rng, [[k for k in calling if not shared(k)], [k for k in calling if shared(k)]], N_CALLEES)
    ok = set(good)
    by_hops: dict[int, list] = {2: [], 3: [], 4: []}
    for a in calling:
        dist, todo = {a: 0}, deque([a])
        while todo:
            x = todo.popleft()
            if dist[x] < 4:
                for y in sorted(t.out_req.get(x, ())):
                    if y not in dist and y in ok:
                        dist[y] = dist[x] + 1
                        todo.append(y)
        for z, h in dist.items():
            if h >= 2:
                by_hops[h].append((a, z, h))
    paths, starts, ends = [], Counter(), Counter()
    for cap in (1, 2, 99):  # different starts and ends first, repeats only when a repository is too small
        for h, want in ((4, 8), (3, 8), (2, 9)):
            pool = sorted(by_hops[h])
            rng.shuffle(pool)
            for a, z, hops in pool:
                have = sum(p[2] == h for p in paths)
                if len(paths) >= N_PATHS or (cap < 99 and have >= want):
                    break
                if starts[a] < cap and ends[z] < cap + 1 and (a, z, hops) not in paths:
                    paths.append((a, z, hops))
                    starts[a] += 1
                    ends[z] += 1
    return {"repo": repo, "eligible_callers": len(called), "eligible_shared": sum(map(shared, called)),
            "callers": [q(k) for k in callers], "callees": [q(k) for k in callees], "paths": [{"from": q(a), "to": q(z), "hops": h} for a, z, h in paths]}


def cmd_oracle(repos: list[str], force: bool) -> None:
    for repo in repos:
        d = truth_dir(repo)
        raw_path = d / f"{repo}.raw.json"
        t0 = time.time()
        if force or not raw_path.exists():
            files = tracked(repo)
            raw = python_oracle(repo, files) if repo in PY else ts_oracle(repo, files)
            raw_path.write_text(json.dumps(raw))
        raw = json.loads(raw_path.read_text())
        qs = questions(repo, Truth(raw))
        st = Counter(s["status"] for f in raw["files"].values() for s in f)
        qs["oracle"] = {"compiler": raw["compiler"], "dependencies": "installed (scripts ignored)", "files": len(raw["files"]), "skipped": len(raw["errors"]), "sites": dict(st)}
        (d / f"{repo}.questions.json").write_text(json.dumps(qs, indent=1))
        print(repo, qs["oracle"], "eligible", qs["eligible_callers"], "shared", qs["eligible_shared"], len(qs["callers"]), len(qs["callees"]),
              Counter(p["hops"] for p in qs["paths"]), f"{time.time() - t0:.0f}s", flush=True)


def load(repo: str) -> tuple[Truth, dict]:
    d = truth_dir(repo)
    return Truth(json.loads((d / f"{repo}.raw.json").read_text())), json.loads((d / f"{repo}.questions.json").read_text())


# ------------------------------------------------------------------ MCP client

class Mcp:
    def __init__(self, cmd: list[str], cwd: Path, env: dict[str, str]):
        self.proc = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.box: queue.Queue = queue.Queue()
        self.n = 0
        threading.Thread(target=self._read, daemon=True).start()
        r = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}}, 120)[0]
        if "result" not in r:
            raise RuntimeError(f"initialize failed: {r}")
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, msg: dict) -> None:
        self.proc.stdin.write(json.dumps(msg).encode() + b"\n")
        self.proc.stdin.flush()

    def _read(self) -> None:
        for line in self.proc.stdout:
            self.box.put((time.perf_counter(), line))
        self.box.put((time.perf_counter(), None))

    def request(self, method: str, params: dict, timeout: float) -> tuple[dict, float]:
        self.n += 1
        msg = {"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}
        t0 = time.perf_counter()
        self._send(msg)
        while True:
            try:
                at, line = self.box.get(timeout=max(0.01, t0 + timeout - time.perf_counter()))
            except queue.Empty:
                return {"error": "timeout"}, (time.perf_counter() - t0) * 1000
            if line is None:
                return {"error": "server exited"}, (time.perf_counter() - t0) * 1000
            try:
                got = json.loads(line)
            except ValueError:
                continue
            if got.get("id") == self.n and "method" not in got:
                return got, (at - t0) * 1000

    def tool(self, name: str, args: dict, timeout: float = 120) -> tuple[str, float, str | None]:
        got, ms = self.request("tools/call", {"name": name, "arguments": args}, timeout)
        if "result" not in got:
            return "", ms, json.dumps(got.get("error"))[:300]
        text = "".join(c.get("text", "") for c in got["result"].get("content", []))
        return text, ms, text[:300] if got["result"].get("isError") else None

    def close(self) -> None:
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()
            self.proc.wait()


# ------------------------------------------------------------------ adapters
# callers()/callees() return {"rows": [[file, line, name, is_module, tier], ...], "error": str|None, "found": bool}
# path() returns {"nodes": [[file, line, name], ...], "error": ..., ...}

def nearest(q: dict, at) -> list:
    """The tool's nodes for a question: same file and name, starting inside the definition (some tools start at the body),
    plus the nodes of its overload signatures, to which some tools attach the calls."""
    at = list(at)
    same = [x for x in at if x[0] == q["file"] and x[2].lstrip("#") == q["name"].lstrip("#")]
    hits = [(ln > q["line"] + 1, abs(ln - q["line"]), i) for _, ln, _, i in same if q["start"] - 1 <= ln <= q["end"] and ln not in q["sigs"]]
    return ([min(hits)[2]] if hits else []) + [i for _, ln, _, i in same if ln in q["sigs"]]


def bfs(out: dict, starts: list, ends: list, limit: int = 8) -> list | None:
    prev, todo = dict.fromkeys(starts), deque((a, 0) for a in starts)
    while todo:
        x, d = todo.popleft()
        if x in ends:
            path = []
            while x is not None:
                path.append(x)
                x = prev[x]
            return path[::-1]
        if d < limit:
            for y in out.get(x, ()):
                if y not in prev:
                    prev[y] = x
                    todo.append((y, d + 1))
    return None


class Codaris:
    paths = "native"

    def __init__(self, repo: str, exe: str, label: str):
        self.mcp = Mcp([exe, "mcp"], src(repo), env_for(f"codaris-{label}"))

    def ask_callers(self, q: dict) -> tuple[str, float, str | None]:
        return self.mcp.tool("codaris_trace", {"symbol": f"{q['file']}:{q['line']}", "relationship": "callers", "limit": 5000, "format": "json"})

    def callers(self, q: dict) -> dict:
        text, _, err = self.ask_callers(q)
        if err:
            return {"rows": [], "error": err, "found": False}
        p = json.loads(text)
        rows = []
        for r in p["rows"]:
            f = r.get("from")
            rows.append([f["path"], f["line"], f["name"], f["kind"] in {"module", "file"}, r["tier"]] if f else [r["path"], 0, "", True, r["tier"]])
        return {"rows": rows, "error": None, "found": bool(p["definitions"]), "truncated": p["truncated"]}

    def callees(self, q: dict) -> dict:
        text, _, err = self.mcp.tool("codaris_trace", {"symbol": f"{q['file']}:{q['line']}", "relationship": "callees", "limit": 5000, "format": "json"})
        if err:
            return {"rows": [], "error": err, "found": False}
        p = json.loads(text)
        return {"rows": [[t["path"], t["line"], t["name"], False, r["tier"]] for r in p["rows"] for t in r["to"] or []], "error": None,
                "found": bool(p["definitions"]), "truncated": p["truncated"]}

    def path(self, a: dict, z: dict) -> dict:
        ends = {"from": f"{a['file']}:{a['line']}"}
        text, _, err = self.mcp.tool("codaris_trace", {**ends, "symbol": f"{z['file']}:{z['line']}", "relationship": "path", "depth": 8, "format": "json"})
        out: dict = {"nodes": None, "error": err}
        spot = lambda e: [e["path"], e["line"], e["name"]]
        if not err:
            rows = [r for r in json.loads(text)["rows"] if r["tier"] != "unresolved" and r.get("from")]
            if rows:
                out["nodes"] = [spot(rows[0]["from"])]
                for i, r in enumerate(rows):
                    tos = r["to"] or []
                    nxt = rows[i + 1]["from"] if i + 1 < len(rows) else None
                    hit = [t for t in tos if (nxt and (t["path"], t["line"]) == (nxt["path"], nxt["line"])) or (not nxt and (t["path"], t["line"]) == (z["file"], z["line"]))]
                    if hit or tos:
                        out["nodes"].append(spot((hit or tos)[0]))
                out["tiers"] = [r["tier"] for r in rows]
        text, _, err = self.mcp.tool("codaris_investigate", {**ends, "to": f"{z['file']}:{z['line']}", "depth": 8, "format": "json"})
        inv: dict = {"nodes": None, "error": err}
        if not err:
            p = json.loads(text)
            if p["paths"]:
                hops = p["paths"][0]["hops"]
                inv["nodes"] = [spot(hops[0]["from"]), *[spot(h["to"]) for h in hops]]
                inv["kinds"] = [h["kind"] for h in hops]
        out["investigate"] = inv
        return out

    def close(self) -> None:
        self.mcp.close()


class Codegraph:
    """callers/callees: documented `codegraph callers|callees --json`; paths: BFS by this harness over codegraph's own call edges (no path query exists)."""
    paths = "assembled"
    exe = ROOT / "tools/npm/node_modules/.bin/codegraph"
    CALLS = {"calls", "instantiates"}

    def __init__(self, repo: str):
        self.dir = WORK / "tools/codegraph" / repo
        self.env = env_for("codegraph", CODEGRAPH_MCP_TOOLS="explore,node,callers,callees")
        db = sqlite3.connect(self.dir / ".codegraph/codegraph.db")
        self.nodes = {i: [f, ln, n, k == "file"] for i, f, ln, n, k in db.execute("select id,file_path,start_line,name,kind from nodes")}
        self.out = defaultdict(list)
        for a, b in db.execute("select source,target from edges where kind in ('calls','instantiates') order by id"):
            self.out[a].append(b)
        self.at = {(f, ln, n): i for i, (f, ln, n, _) in self.nodes.items() if not i.startswith(("import", "file"))}
        db.close()
        self.mcp: Mcp | None = None

    def node(self, q: dict) -> list:
        return nearest(q, ((f, ln, n, i) for (f, ln, n), i in self.at.items()))

    def cli(self, verb: str, q: dict) -> dict:
        node = self.node(q)
        r = subprocess.run([str(self.exe), verb, q["name"], "-f", q["file"], "-l", "5000", "-j"], cwd=self.dir, env=self.env, capture_output=True, text=True, timeout=120)
        try:
            p = json.loads(r.stdout)
        except ValueError:
            missing = "not found" in (r.stdout + r.stderr).lower()
            return {"rows": [], "error": None if missing else (r.stdout + r.stderr)[:300], "found": False}
        defs = [d for d in p.get("definitions", []) if d["definition"].get("id") in node or set(node) & set(d.get("roots", []))]
        rows = [[*(self.nodes[c["id"]] if c["id"] in self.nodes else [c["filePath"], c["startLine"], c["name"], c["kind"] == "file"]), "calls"]
                for d in defs for c in d[verb] if self.CALLS & set(c.get("relationships", ["calls"]))]
        return {"rows": rows, "error": None, "found": bool(defs)}

    def callers(self, q: dict) -> dict:
        return self.cli("callers", q)

    def callees(self, q: dict) -> dict:
        return self.cli("callees", q)

    def path(self, a: dict, z: dict) -> dict:
        x, y = self.node(a), self.node(z)
        p = bfs(self.out, x, y)
        return {"nodes": p and [self.nodes[i][:3] for i in p], "error": None}

    def ask_callers(self, q: dict) -> tuple[str, float, str | None]:
        if not self.mcp:
            self.mcp = Mcp([str(self.exe), "serve", "--mcp", "--no-watch", "-p", str(self.dir)], self.dir, self.env)
        return self.mcp.tool("codegraph_callers", {"symbol": q["name"], "file": q["file"], "limit": 5000, "projectPath": str(self.dir)})

    def close(self) -> None:
        if self.mcp:
            self.mcp.close()


class Cbm:
    """Warm MCP trace_path by qualified name; paths: BFS by this harness over its CALLS edges (trace_path lists reachable functions without the chain)."""
    paths = "assembled"

    def __init__(self, repo: str):
        base = WORK / "tools/cbm" / repo
        base.mkdir(parents=True, exist_ok=True)
        env = {**env_for("cbm"), "HOME": str(ROOT / "tools/cbmhome"), "CBM_CACHE_DIR": str(base)}
        for attempt in range(5):  # its background daemon of the previous repository may still be shutting down
            try:
                self.mcp = Mcp([str(ROOT / "tools/cbm/bin/codebase-memory-mcp")], src(repo), env)
                break
            except (RuntimeError, OSError):
                if attempt == 4:
                    raise
                time.sleep(3)
        mark = base / "project.txt"
        if not mark.exists():
            t0 = time.time()
            text, _, err = self.mcp.tool("index_repository", {"repo_path": str(src(repo))}, 900)
            if err:
                raise RuntimeError(err)
            mark.write_text(json.loads(text)["project"])
            (base / "seconds.txt").write_text(f"{time.time() - t0:.2f}")
        self.project = mark.read_text()
        self.nodes, self.at, self.out = {}, {}, defaultdict(list)
        cols = "{0}.qualified_name,{0}.file_path,{0}.start_line,{0}.name"
        for label in ("Module", "File", "Class", "Function", "Method", "Variable", "Interface", "Type"):
            for qn, f, ln, n in self.cypher(f"MATCH (n:{label}) RETURN " + cols.format("n")):
                self.nodes[qn] = [f, int(ln or 0), n, label in {"Module", "File"}]
                if label not in {"Module", "File", "Class", "Interface", "Type"}:
                    self.at[(f, int(ln or 0), n)] = qn
        for a, b in self.cypher("MATCH (a)-[r:CALLS]->(b) RETURN a.qualified_name,b.qualified_name"):
            self.out[a].append(b)

    def cypher(self, query: str) -> list:
        text, _, err = self.mcp.tool("query_graph", {"project": self.project, "query": query, "max_rows": 99998, "format": "json", "max_output_tokens": 1000000})
        if err:
            raise RuntimeError(err)
        p = json.loads(text)
        rows = p["rows"]
        while p.get("has_more"):
            text, _, err = self.mcp.tool("query_graph", {"project": self.project, "query": query, "max_rows": 99998, "format": "json", "max_output_tokens": 1000000, "cursor": p["next_cursor"]})
            if err:
                raise RuntimeError(err)
            p = json.loads(text)
            rows += p["rows"]
        return rows

    def node(self, q: dict) -> list:
        return nearest(q, ((f, ln, n, qn) for (f, ln, n), qn in self.at.items()))

    def trace(self, qn: str, direction: str) -> tuple[str, float, str | None]:
        return self.mcp.tool("trace_path", {"project": self.project, "function_name": qn, "direction": direction, "depth": 1, "limit": 5000,
                                            "max_output_tokens": 1000000, "include_tests": True, "format": "json"})

    def _rows(self, q: dict, direction: str, key: str) -> dict:
        rows, found = [], self.node(q)
        for qn in found:
            text, _, err = self.trace(qn, direction)
            if err:
                return {"rows": [], "error": err, "found": True}
            for g in json.loads(text).get(key, {}).get("groups", []):
                for r in g["rows"]:
                    full = f"{g['qn_prefix']}.{r[0]}" if g["qn_prefix"] else r[0]
                    if full in self.nodes:
                        rows.append([*self.nodes[full], "calls"])
        return {"rows": rows, "error": None, "found": bool(found)}

    def callers(self, q: dict) -> dict:
        return self._rows(q, "inbound", "callers")

    def callees(self, q: dict) -> dict:
        return self._rows(q, "outbound", "callees")

    def path(self, a: dict, z: dict) -> dict:
        x, y = self.node(a), self.node(z)
        p = bfs(self.out, x, y)
        return {"nodes": p and [self.nodes[i][:3] if i in self.nodes else ["?", 0, i] for i in p], "error": None}

    def ask_callers(self, q: dict) -> tuple[str, float, str | None] | None:
        qn = self.node(q)
        return self.trace(qn[0], "inbound") if qn else None

    def close(self) -> None:
        self.mcp.close()


class Repowise:
    """All stored `calls` edges at or above the 0.7 confidence its MCP server serves (get_context caps the list at 50 and banks the rest)."""
    paths = "assembled"

    def __init__(self, repo: str):
        self.dir = WORK / "tools/repowise" / repo
        self.env = env_for("repowise")
        db = sqlite3.connect(self.dir / ".repowise/wiki.db")
        self.nodes = {i: [f or i, ln or 0, n or "", t == "file" or k == "module"] for i, t, k, n, f, ln in
                      db.execute("select node_id,node_type,kind,name,file_path,start_line from graph_nodes")}
        self.out, self.inn = defaultdict(list), defaultdict(list)
        for a, b in db.execute("select source_node_id,target_node_id from graph_edges where edge_type='calls' and confidence>=0.7 order by source_node_id,target_node_id"):
            self.out[a].append(b)
            self.inn[b].append(a)
        db.close()
        self.mcp: Mcp | None = None

    def node(self, q: dict) -> list:
        return nearest(q, ((f, ln, n, i) for i, (f, ln, n, m) in self.nodes.items() if not m))

    def _rows(self, q: dict, edges: dict) -> dict:
        found = self.node(q)
        return {"rows": [[*self.nodes[x], "calls"] for i in found for x in edges.get(i, ()) if x in self.nodes], "error": None, "found": bool(found)}

    def callers(self, q: dict) -> dict:
        """Stored edges plus the direct rows only the MCP answer adds (interface dispatch); its callers-of-a-wrapper rows are a second hop."""
        out = self._rows(q, self.inn)
        got = self.ask_callers(q)
        if got and got[2]:
            return {**out, "error": got[2]}
        if got:
            card = next(iter(json.loads(got[0])["targets"].values()))
            have = {tuple(r[:3]) for r in out["rows"]}
            for c in card.get("callers", []):
                row = self.nodes.get(c.get("symbol_id"))
                if row and not c.get("via_wrapper") and tuple(row[:3]) not in have:
                    out["rows"].append([*row, "calls"])
        return out

    def callees(self, q: dict) -> dict:
        return self._rows(q, self.out)

    def path(self, a: dict, z: dict) -> dict:
        x, y = self.node(a), self.node(z)
        p = bfs(self.out, x, y)
        return {"nodes": p and [self.nodes[i][:3] for i in p], "error": None}

    def ask_callers(self, q: dict) -> tuple[str, float, str | None] | None:
        if not self.mcp:
            self.mcp = Mcp([str(ROOT / "tools/repowise/bin/repowise"), "mcp", str(self.dir), "--no-workspace"], self.dir, self.env)
        i = self.node(q)
        return self.mcp.tool("get_context", {"targets": i[:1], "include": ["callers"]}) if i else None

    def close(self) -> None:
        if self.mcp:
            self.mcp.close()


class Graphify:
    """graph.json `calls` links, the data `graphify callers|callees|chain` read, addressed by file and line."""
    paths = "native"

    def __init__(self, repo: str):
        self.dir = WORK / "tools/graphify" / repo
        self.env = env_for("graphify")
        g = json.loads((self.dir / "graphify-out/graph.json").read_text())
        num = lambda s: int(re.search(r"L(\d+)", s or "L0").group(1)) if re.search(r"L(\d+)", s or "") else 0
        self.nodes = {}
        for n in g["nodes"]:
            label, f = n.get("label") or "", n.get("source_file") or ""
            self.nodes[n["id"]] = [f, num(n.get("source_location")), re.sub(r"\(\)$", "", label).split(".")[-1], label == os.path.basename(f) or f.endswith("/" + label) or label == f]
        self.out, self.inn = defaultdict(list), defaultdict(list)
        for e in g["links"]:
            if e["relation"] == "calls":
                self.out[e["source"]].append(e["target"])
                self.inn[e["target"]].append(e["source"])
        self.mcp: Mcp | None = None

    node = Repowise.node
    _rows = Repowise._rows
    callees = Repowise.callees
    path = Repowise.path

    def callers(self, q: dict) -> dict:
        return self._rows(q, self.inn)

    def ask_callers(self, q: dict) -> tuple[str, float, str | None]:
        """The CLI: no warm interface offers the callers query with a file-qualified name."""
        name = f"{q['file']}:{q['owner']}.{q['name']}" if q["owner"] else f"{q['file']}:{q['name']}"
        t0 = time.perf_counter()
        r = subprocess.run([str(ROOT / "tools/graphify/bin/graphify"), "callers", name], cwd=self.dir, env=self.env, capture_output=True, text=True, timeout=120)
        return r.stdout, (time.perf_counter() - t0) * 1000, None if r.returncode in (0, 3, 4) else r.stderr[:300]

    def close(self) -> None:
        pass


class Rg:
    """Every `rg -w NAME` line except the definition, credited to the function the oracle puts it in."""
    paths = "none"

    def __init__(self, repo: str):
        self.repo = repo
        self.globs = ["-g", "*.py"] if repo in PY else [x for e in ("ts", "tsx", "mts", "cts") for x in ("-g", f"*.{e}")]

    def ask_callers(self, q: dict) -> tuple[str, float, str | None]:
        t0 = time.perf_counter()
        r = subprocess.run(["rg", "-n", "-w", "--no-heading", "-F", *self.globs, "--", q["name"], "."], cwd=src(self.repo), capture_output=True, text=True, timeout=60)
        return r.stdout, (time.perf_counter() - t0) * 1000, r.stderr[:200] if r.returncode > 1 else None

    def callers(self, q: dict) -> dict:
        text, _, err = self.ask_callers(q)
        rows = []
        for line in text.splitlines():
            f, ln, _ = line.split(":", 2)
            f = f.removeprefix("./")
            if (f, int(ln)) != (q["file"], q["line"]):
                rows.append([f, int(ln), "", False, "text"])
        return {"rows": rows, "error": err, "found": True}

    def callees(self, q: dict) -> None:
        return None

    def path(self, a: dict, z: dict) -> None:
        return None

    def close(self) -> None:
        pass


def open_tool(tool: str, repo: str, args: argparse.Namespace):
    if tool == "codaris":
        return Codaris(repo, args.codaris, args.label)
    return {"codegraph": Codegraph, "cbm": Cbm, "repowise": Repowise, "graphify": Graphify, "rg": Rg}[tool](repo)


def tag(tool: str, label: str) -> str:
    return f"codaris-{label}" if tool == "codaris" else tool


def guarded(fn, *a) -> dict | None:
    try:
        return fn(*a)
    except (subprocess.TimeoutExpired, RuntimeError, KeyError, ValueError, OSError) as e:
        return {"rows": [], "nodes": None, "found": False, "error": f"{type(e).__name__}: {str(e)[:200]}"}


def cmd_index(repos: list[str]) -> None:
    npm, rw, gf = ROOT / "tools/npm/node_modules/.bin/codegraph", ROOT / "tools/repowise/bin/repowise", ROOT / "tools/graphify/bin/graphify"
    jobs = {
        "codegraph": ([str(npm), "init", "."], ".codegraph/codegraph.db"),
        "graphify": ([str(gf), "update", "."], "graphify-out/graph.json"),
        "repowise": ([str(rw), "init", ".", "--no-prose", "--no-editor-setup", "--no-hook", "--no-distill-hook", "--no-claude-md", "--no-agents", "--no-workspace",
                      "--embedder", "mock", "--yes"], ".repowise/wiki.db"),
    }
    for repo in repos:
        for tool, (cmd, made) in jobs.items():
            d = WORK / "tools" / tool / repo
            if (d / made).exists() and (d.parent / f"{repo}.ok").exists():
                continue
            shutil.rmtree(d, ignore_errors=True)
            shutil.copytree(src(repo), d, symlinks=True)
            t0 = time.time()
            r = subprocess.run(cmd, cwd=d, env=env_for(tool), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=2400)
            print(tool, repo, "rc", r.returncode, f"{time.time() - t0:.1f}s", flush=True)
            if r.returncode:
                print(r.stderr[-1500:])
            else:
                (d.parent / f"{repo}.ok").write_text(f"{time.time() - t0:.2f}")
        Cbm(repo).close()


def cmd_answer(repos: list[str], tools: list[str], args: argparse.Namespace) -> None:
    for repo in repos:
        qs = json.loads((truth_dir(repo) / f"{repo}.questions.json").read_text())
        for tool in tools:
            t0 = time.time()
            t = open_tool(tool, repo, args)
            try:
                out = {"tool": tool, "repo": repo, "paths_by": t.paths,
                       "callers": [guarded(t.callers, q) for q in qs["callers"]],
                       "callees": [guarded(t.callees, q) for q in qs["callees"]],
                       "paths": [guarded(t.path, p["from"], p["to"]) for p in qs["paths"]]}
            finally:
                t.close()
            (ans_dir(repo) / f"{tag(tool, args.label)}-{repo}.json").write_text(json.dumps(out))
            every = [a for part in ("callers", "callees", "paths") for a in out[part] if a]
            print(repo, tag(tool, args.label), "errors", sum(bool(a["error"]) for a in every), "callers found", sum(bool(a["found"]) for a in out["callers"]),
                  "rows", sum(len(a["rows"]) for a in out["callers"]), f"{time.time() - t0:.0f}s", flush=True)


def cmd_latency(repos: list[str], tools: list[str], args: argparse.Namespace) -> None:
    for repo in repos:
        qs = json.loads((truth_dir(repo) / f"{repo}.questions.json").read_text())["callers"]
        for tool in tools:
            t = open_tool(tool, repo, args)
            rec = {"tool": tool, "repo": repo, "ms": [[] for _ in qs], "errors": 0, "skipped": 0, "load": os.getloadavg()[0]}
            try:
                first = next((r for q in qs if (r := t.ask_callers(q))), None)
                rec["first_query_ms"] = first and round(first[1], 2)
                for q in qs[:3]:
                    t.ask_callers(q)
                for _ in range(3):
                    for i, q in enumerate(qs):
                        r = t.ask_callers(q)
                        if r is None:
                            rec["skipped"] += 1
                            continue
                        rec["errors"] += r[2] is not None
                        rec["ms"][i].append(round(r[1], 3))
            finally:
                t.close()
            (ans_dir(repo) / f"latency-{tag(tool, args.label)}-{repo}.json").write_text(json.dumps(rec))
            flat = sorted(x for m in rec["ms"] for x in m)
            print(repo, tag(tool, args.label), "first", rec["first_query_ms"], "p50", pct(flat, 50), "p95", pct(flat, 95), "p99", pct(flat, 99), "max", flat[-1] if flat else None,
                  "errors", rec["errors"], "skipped", rec["skipped"], flush=True)


# ------------------------------------------------------------------ scoring

def pct(s: list[float], p: float) -> float | None:
    if not s:
        return None
    k = (len(s) - 1) * p / 100
    lo = int(k)
    return round(s[lo] + (s[min(lo + 1, len(s) - 1)] - s[lo]) * (k - lo), 2)


def keep(rows: list, mode: str) -> list:
    if mode == "inferred":
        return [r for r in rows if r[4] in {"inferred", "compiler"}]
    return [r for r in rows if r[4] != "unresolved"]


def grade_callers(t: Truth, q: dict, rows: list) -> dict:
    me = (q["file"], q["line"])
    want = {k: acc for k, acc in t.hard_in[me].items() if k != me}
    said = {t.locate(r[0], r[1], r[2], r[3]) for r in rows} - {None, me}
    right, wrong, open_ = set(), set(), set()
    for k in said:
        if any(k in acc for acc in want.values()):
            right.add(k)
        elif k in t.soft_in[me] or k in t.open_names[q["name"]] or any(k in acc and t.related(me, o) for acc, o in t.named[q["name"]]):
            open_.add(k)
        else:
            wrong.add(k)
    missed = [k for k, acc in want.items() if not acc & right]
    return {"tp_p": len(right), "fp": len(wrong), "tp_r": len(want) - len(missed), "want": len(want), "open": len(open_),
            "wrong": sorted(wrong), "missed": sorted(missed)}


def grade_callees(t: Truth, q: dict, rows: list) -> dict:
    me = (q["file"], q["line"])
    want = t.out_req[me] - {me}
    said = {t.callee_key(*r[:3]) for r in rows} - {None, me}
    right, wrong, open_ = said & want, set(), set()
    for k in said - want:
        if k in t.out_opt[me] or t.decls[k]["name"] in t.out_open[me] or any(t.related(k, w) for w in want | t.out_opt[me]):
            open_.add(k)
        else:
            wrong.add(k)
    return {"tp_p": len(right), "fp": len(wrong), "tp_r": len(right), "want": len(want), "open": len(open_), "wrong": sorted(wrong), "missed": sorted(want - right)}


def grade_path(t: Truth, p: dict, nodes: list | None) -> str:
    if not nodes:
        return "none"
    keys = [t.locate(n[0], n[1], n[2]) for n in nodes]
    start = t.decls.get(keys[0]) if keys[0] else None
    if start and keys[0][0] == p["from"]["file"] and p["from"]["start"] <= start["line"] <= p["from"]["end"]:
        keys[0] = (p["from"]["file"], p["from"]["line"])  # the first call sits in a function nested in the start: accepted for every tool
    if keys[0] != (p["from"]["file"], p["from"]["line"]) or keys[-1] != (p["to"]["file"], p["to"]["line"]) or len(keys) < 2:
        return "wrong ends"
    hops = [t.path_edge(a, b) if a and b else "bad" for a, b in zip(keys, keys[1:])]
    return "bad hop" if "bad" in hops else "unverifiable hop" if "open" in hops else "valid"


def prf(gs: list[dict]) -> dict:
    tp, fp, hit, want = (sum(g[k] for g in gs) for k in ("tp_p", "fp", "tp_r", "want"))
    p, r = tp / (tp + fp) if tp + fp else 0.0, hit / want if want else 0.0
    f = 2 * p * r / (p + r) if p + r else 0.0
    return {"precision": round(p, 4), "recall": round(r, 4), "f1": round(f, 4), "macro_f1": round(sum(map(f1, gs)) / len(gs), 4) if gs else 0.0,
            "edges": want, "wrong": fp, "unjudged": sum(g["open"] for g in gs), "questions": len(gs)}


def f1(g: dict) -> float:
    p, r = g["tp_p"] / (g["tp_p"] + g["fp"]) if g["tp_p"] + g["fp"] else 0.0, g["tp_r"] / g["want"] if g["want"] else 0.0
    return 2 * p * r / (p + r) if p + r else 0.0


def boot(ours: list, theirs: list, stat) -> list[float]:
    rng = random.Random(SEED)
    n, ds = len(ours), []
    for _ in range(BOOT):
        idx = [rng.randrange(n) for _ in range(n)]
        ds.append(stat([ours[i] for i in idx]) - stat([theirs[i] for i in idx]))
    ds.sort()
    return [round(stat(ours) - stat(theirs), 4), round(ds[int(0.025 * BOOT)], 4), round(ds[int(0.975 * BOOT) - 1], 4)]


def versus(per: dict[str, list], us: str, rivals: list[str], stats: dict) -> dict:
    out = {}
    for name, stat in stats.items():
        best = max(rivals, key=lambda r: stat(per[r]))
        d, lo, hi = boot(per[us], per[best], stat)
        out[name] = {"best_rival": best, "ours": round(stat(per[us]), 4), "theirs": round(stat(per[best]), 4), "diff": d, "ci95": [lo, hi],
                     "verdict": "win" if lo > 0 else "loss" if hi < 0 else "tie"}
    return out


def score_split(repos: list[str], label: str, detail: bool) -> dict:
    us = f"codaris-{label}"
    tools = [us, *RIVALS]
    per: dict[str, dict[str, list]] = {k: defaultdict(list) for k in ("callers", "callees", "paths")}
    table: dict = {"callers": defaultdict(dict), "callees": defaultdict(dict), "paths": defaultdict(dict), "latency": defaultdict(dict)}
    strata: dict[str, dict[str, list]] = {"unique": defaultdict(list), "shared": defaultdict(list)}
    out: dict = {"oracle": {}, "errors": defaultdict(int), "not_found": defaultdict(int)}
    rows_out, slow = [], []
    pooled = defaultdict(list)
    for repo in repos:
        t, qs = load(repo)
        out["oracle"][repo] = {**qs["oracle"], "eligible_definitions": qs["eligible_callers"], "questions": [len(qs["callers"]), len(qs["callees"]), len(qs["paths"])]}
        for tool in tools:
            a = json.loads((ans_dir(repo) / f"{tool}-{repo}.json").read_text())
            for part in ("callers", "callees", "paths"):
                out["errors"][tool] += sum(bool(x and (x["error"] or (x.get("investigate") or {}).get("error"))) for x in a[part])
            out["not_found"][tool] += sum(not x["found"] for x in a["callers"])
            for mode in ("all", "inferred") if tool == us else ("all",):
                name = tool if mode == "all" else f"{tool} (inferred only)"
                gs = [grade_callers(t, q, keep(x["rows"], mode)) for q, x in zip(qs["callers"], a["callers"])]
                per["callers"][name] += gs
                table["callers"][repo][name] = prf(gs)
                for q, g in zip(qs["callers"], gs):
                    strata["shared" if q["shared"] else "unique"][name].append(g)
                if detail:
                    rows_out += [{"task": "callers", "repo": repo, "tool": name, "q": f"{q['file']}:{q['line']} {q['name']}", "f1": round(f1(g), 3), "want": g["want"],
                                  "wrong": [f"{f}:{ln}" for f, ln in g["wrong"][:6]], "missed": [f"{f}:{ln}" for f, ln in g["missed"][:6]], "n_wrong": g["fp"], "n_missed": len(g["missed"])}
                                 for q, g in zip(qs["callers"], gs) if f1(g) < 1 and tool == us]
                if a["callees"] and a["callees"][0] is not None:
                    gs = [grade_callees(t, q, keep(x["rows"], mode)) for q, x in zip(qs["callees"], a["callees"])]
                    per["callees"][name] += gs
                    table["callees"][repo][name] = prf(gs)
                    if detail and tool == us:
                        rows_out += [{"task": "callees", "repo": repo, "tool": name, "q": f"{q['file']}:{q['line']} {q['name']}", "f1": round(f1(g), 3), "want": g["want"],
                                      "wrong": [f"{f}:{ln}" for f, ln in g["wrong"][:6]], "missed": [f"{f}:{ln}" for f, ln in g["missed"][:6]]} for q, g in zip(qs["callees"], gs) if f1(g) < 1]
            if a["paths_by"] != "none":
                kinds = {tool: [x and x["nodes"] for x in a["paths"]]}
                if tool == us:
                    kinds[f"{tool} (investigate)"] = [(x.get("investigate") or {}).get("nodes") for x in a["paths"]]
                for name, chains in kinds.items():
                    got = [grade_path(t, p, n) for p, n in zip(qs["paths"], chains)]
                    per["paths"][name] += [float(g == "valid") for g in got]
                    table["paths"][repo][name] = dict(Counter(got))
                    if detail and tool == us:
                        rows_out += [{"task": "path", "repo": repo, "tool": name, "q": f"{p['from']['file']}:{p['from']['line']} -> {p['to']['file']}:{p['to']['line']}", "hops": p["hops"], "result": g,
                                      "chain": n and [f"{x[0]}:{x[1]}" for x in n]} for p, g, n in zip(qs["paths"], got, chains) if g != "valid"]
            lat = ans_dir(repo) / f"latency-{tool}-{repo}.json"
            if lat.exists():
                rec = json.loads(lat.read_text())
                flat = sorted(x for m in rec["ms"] for x in m)
                pooled[tool] += flat
                table["latency"][repo][tool] = {"p50": pct(flat, 50), "p95": pct(flat, 95), "p99": pct(flat, 99), "max": flat[-1] if flat else None, "n": len(flat),
                                                "first": rec["first_query_ms"], "errors": rec["errors"], "skipped": rec["skipped"]}
                if tool == us:
                    truth_n = {(q["file"], q["line"]): len(t.hard_in[(q["file"], q["line"])]) for q in qs["callers"]}
                    slow += [{"repo": repo, "target": f"{q['file']}:{q['line']}", "name": q["name"], "ms": m, "callers_in_truth": truth_n[(q["file"], q["line"])],
                              "rows": len(x["rows"]), "unresolved_rows": sum(r[4] == "unresolved" for r in x["rows"])} for q, m, x in zip(qs["callers"], rec["ms"], a["callers"]) if m]
    out["pooled"] = {k: {n: prf(g) for n, g in per[k].items()} for k in ("callers", "callees")}
    out["pooled"]["paths_valid"] = {n: [int(sum(v)), len(v)] for n, v in per["paths"].items()}
    out["pooled"]["latency"] = {n: {"p50": pct(sorted(v), 50), "p95": pct(sorted(v), 95), "p99": pct(sorted(v), 99), "max": max(v), "n": len(v)} for n, v in pooled.items() if v}
    out["strata"] = {s: {n: prf(g) for n, g in d.items()} for s, d in strata.items()}
    micro = lambda gs: prf(gs)["f1"]
    macro = lambda gs: sum(map(f1, gs)) / len(gs)
    mean = lambda v: sum(v) / len(v)
    prec, rec_ = lambda gs: prf(gs)["precision"], lambda gs: prf(gs)["recall"]
    fours = {"micro_f1": micro, "macro_f1": macro, "precision": prec, "recall": rec_}
    out["vs_best"] = {
        "callers": versus(per["callers"], us, RIVALS, fours),
        "callers (inferred only)": versus(per["callers"], f"{us} (inferred only)", RIVALS, fours),
        "callees": versus(per["callees"], us, [r for r in RIVALS if r in per["callees"]], fours),
        "paths": versus(per["paths"], us, [r for r in RIVALS if r in per["paths"]], {"valid": mean}),
        "paths (investigate)": versus(per["paths"], f"{us} (investigate)", [r for r in RIVALS if r in per["paths"]], {"valid": mean}),
    }
    out["per_repo"] = {k: dict(v) for k, v in table.items()}
    if detail:
        slow.sort(key=lambda s: -sorted(s["ms"])[len(s["ms"]) // 2])
        out["slowest_10_codaris"] = slow[:10]
        out["codaris_failures"] = rows_out
    return out


def cmd_score(args: argparse.Namespace) -> None:
    dev, held = score_split(DEV, args.label, True), score_split(HELD, args.label, False)
    report = {"benchmark": "typed_callgraph", "label": args.label, "seed": SEED, "bootstrap": BOOT, "dev": dev, "heldout": held}
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / f"typed_callgraph-{args.label}.json").write_text(json.dumps(report, indent=1, sort_keys=False))
    for split, d in (("DEV", dev), ("HELD-OUT", held)):
        print(f"\n===== {split}   errors {dict(d['errors'])}   targets not found {dict(d['not_found'])}")
        for task in ("callers", "callees"):
            print(f"-- {task}: P / R / micro F1 / macro F1")
            repos = list(d["per_repo"][task])
            for tool in d["pooled"][task]:
                cells = [f"{x['precision']:.2f} {x['recall']:.2f} {x['f1']:.2f} {x['macro_f1']:.2f}" for x in [d["pooled"][task][tool], *(d["per_repo"][task][r][tool] for r in repos)]]
                print(f"{tool:36s} " + " | ".join(cells))
            print(" " * 37 + " | ".join(["pooled", *repos]))
        print("-- strata (callers micro F1 / macro F1):", {s: {n: (x["f1"], x["macro_f1"]) for n, x in v.items()} for s, v in d["strata"].items()})
        print("-- paths valid:", d["pooled"]["paths_valid"])
        for r, v in d["per_repo"]["paths"].items():
            print("  ", r, v)
        for k, v in d["vs_best"].items():
            for m, x in v.items():
                print(f"   {k:26s} {m:10s} {x['ours']:.3f} vs {x['best_rival']} {x['theirs']:.3f}  diff {x['diff']:+.3f} [{x['ci95'][0]:+.3f}, {x['ci95'][1]:+.3f}] {x['verdict']}")
        for r, v in {"pooled": d["pooled"]["latency"], **d["per_repo"]["latency"]}.items():
            print("-- latency", r, {n: (x["p50"], x["p95"], x["p99"], x["max"]) for n, x in v.items()})
    for s in dev.get("slowest_10_codaris", []):
        print("slow", s)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["oracle", "index", "answer", "latency", "score"])
    ap.add_argument("--repos", default=",".join(DEV + HELD))
    ap.add_argument("--tools", default="codaris," + ",".join(RIVALS))
    ap.add_argument("--codaris", default=str(ROOT / "bin/codaris-v0.4.0"))
    ap.add_argument("--label", default="v0.4.0")
    ap.add_argument("--out", default=".")
    ap.add_argument("--force", action="store_true")
    args = ap.parse_args()
    repos, tools = args.repos.split(","), args.tools.split(",")
    if args.command == "oracle":
        cmd_oracle(repos, args.force)
    elif args.command == "index":
        cmd_index(repos)
    elif args.command == "answer":
        cmd_answer(repos, tools, args)
    elif args.command == "latency":
        cmd_latency(repos, tools, args)
    else:
        cmd_score(args)


if __name__ == "__main__":
    main()
