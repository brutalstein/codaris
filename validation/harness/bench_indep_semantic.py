#!/usr/bin/env python3
"""Independent, objective semantic call-graph, multi-hop tracing, and tail-latency benchmark.

Compares Codaris v0.3.0 head-to-head against real installed competitors:
  - codaris_v030        (Codaris v0.3.0 warm MCP: codaris_trace + codaris_investigate)
  - codebase_memory_mcp (codebase-memory-mcp v0.13.0 warm MCP: trace_path + SQLite node map)
  - repowise            (repowise 0.66.0 AST + tsconfig call graph)
  - graphify            (graphifyy 0.9.137 code-only AST graph)
  - ast_grep_baseline   (ast-grep / sg structural call-pattern baseline)
  - ripgrep_name_baseline (ripgrep -w lexical word-match baseline)

Graded against independent compiler/type-checker oracles:
  - TypeScript: real TypeScript Compiler API (`ts.createProgram` + `checker.getSymbolAtLocation`)
    on colinhacks/zod, honojs/hono, and statelyai/xstate.
  - Python: real `pyright-langserver --stdio` (`textDocument/definition`) + Python AST
    on psf/requests and fastapi/fastapi.
  - Rust (honest non-typed evaluation): tree-sitter-rust AST ground truth (unique + scoped/overloaded)
    on BurntSushi/ripgrep, including Codaris's documented fallback (`codaris_context`) alongside
    `codaris_trace` (which does not support Rust).

All mutable state/caches are isolated inside C:\\Users\\cenke\\.codaris-bench\\runs\\semantic\\.
Corpora under C:\\Users\\cenke\\.codaris-bench\\corpora\\ are NEVER modified.
"""
from __future__ import annotations

import ast
from collections import Counter, defaultdict, deque
import json
import math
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
from typing import Any
from urllib.parse import unquote, urlparse
from urllib.request import url2pathname
import zlib

# ---------------------------------------------------------------------------
# Configuration & Installed Tool Paths
# ---------------------------------------------------------------------------

CODARIS_EXE = Path(r"C:\Tools\Codaris\codaris.exe")
RG_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\rg.exe")
CBM_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\codebase-memory-mcp.exe")
VENV_PY = Path(r"C:\Users\cenke\.codaris-bench\venv\Scripts\python.exe")
PYRIGHT_LSP = Path(r"C:\Users\cenke\.codaris-bench\venv\Scripts\pyright-langserver.exe")
NODE_TOOLS_DIR = Path(r"C:\Users\cenke\.codaris-bench\node")
CORPORA_MANIFEST = Path(r"C:\Users\cenke\.codaris-bench\corpora\manifest.json")
STATE_ROOT = Path(r"C:\Users\cenke\.codaris-bench\runs\semantic")
OUT_JSON = (
    Path(__file__).resolve().parents[2]
    / "validation"
    / "results"
    / "20261229-independent-competitors"
    / "semantic_graphs.json"
)

SEED = 20261229
SAMPLE_TARGETS = 40
SAMPLE_CHAINS = 25
RUST_UNIQUE_TARGETS = 15
RUST_OVERLOADED_TARGETS = 10
CALLABLE_KINDS = {"function", "method", "class"}

REPO_SPECS = [
    {"key": "zod", "lang": "typescript", "scope": "packages/zod/src"},
    {"key": "hono", "lang": "typescript", "scope": "src"},
    {"key": "xstate", "lang": "typescript", "scope": "packages/core/src"},
    {"key": "requests", "lang": "python", "scope": "src/requests"},
    {"key": "fastapi", "lang": "python", "scope": "fastapi"},
]

RUST_SPEC = {"key": "ripgrep", "lang": "rust", "scope": "crates"}

# ---------------------------------------------------------------------------
# Utility helpers
# ---------------------------------------------------------------------------


def norm_rel(p: str | Path, root: Path | None = None) -> str:
    s = str(p).replace("\\", "/")
    if root is not None:
        try:
            return Path(p).resolve().relative_to(root.resolve()).as_posix()
        except Exception:
            root_s = root.resolve().as_posix().rstrip("/") + "/"
            if s.lower().startswith(root_s.lower()):
                return s[len(root_s):]
    while s.startswith("./"):
        s = s[2:]
    return s


def percentile(values: list[float], pct: float) -> float | None:
    if not values:
        return None
    s = sorted(values)
    if len(s) == 1:
        return round(s[0], 3)
    k = (len(s) - 1) * (pct / 100.0)
    lo = math.floor(k)
    hi = math.ceil(k)
    if lo == hi:
        return round(s[lo], 3)
    return round(s[lo] + (s[hi] - s[lo]) * (k - lo), 3)


def latency_stats(times_ms: list[float]) -> dict[str, Any]:
    if not times_ms:
        return {"count": 0, "p50_ms": None, "p95_ms": None, "p99_ms": None, "max_ms": None, "mean_ms": None}
    return {
        "count": len(times_ms),
        "p50_ms": percentile(times_ms, 50),
        "p95_ms": percentile(times_ms, 95),
        "p99_ms": percentile(times_ms, 99),
        "max_ms": round(max(times_ms), 3),
        "mean_ms": round(sum(times_ms) / len(times_ms), 3),
    }


def prf1(tp_prec: int, pred_total: int, tp_rec: int, gt_total: int) -> dict[str, Any]:
    p = tp_prec / pred_total if pred_total > 0 else (1.0 if gt_total == 0 else 0.0)
    r = tp_rec / gt_total if gt_total > 0 else 1.0
    f1 = (2 * p * r / (p + r)) if (p + r) > 0 else 0.0
    return {
        "tp_prec": tp_prec,
        "predicted": pred_total,
        "tp_rec": tp_rec,
        "ground_truth": gt_total,
        "precision": round(p, 4),
        "recall": round(r, 4),
        "f1": round(f1, 4),
    }


def is_test_path(rel_path: str) -> bool:
    low = rel_path.lower()
    parts = low.split("/")
    if any(p in ("tests", "test", "__tests__", "benchmarks", "examples", "docs", "docs_src") for p in parts):
        return True
    name = parts[-1]
    return (
        name.endswith(".test.ts")
        or name.endswith(".spec.ts")
        or name.endswith(".test.tsx")
        or name.endswith(".spec.tsx")
        or name.startswith("test_")
        or name.endswith("_test.py")
    )


def list_scope_files(repo: Path, scope: str, lang: str) -> list[str]:
    exts = {"typescript": (".ts", ".tsx"), "python": (".py",), "rust": (".rs",)}[lang]
    base = repo / scope
    out = []
    for p in sorted(base.rglob("*")):
        if not p.is_file():
            continue
        if p.name.endswith(".d.ts"):
            continue
        if not any(p.name.endswith(e) for e in exts):
            continue
        rel = p.relative_to(repo).as_posix()
        if is_test_path(rel):
            continue
        out.append(rel)
    return out


# ---------------------------------------------------------------------------
# Minimal JSON-RPC stdio MCP client (works for both Codaris and CBM)
# ---------------------------------------------------------------------------


class SimpleMcpClient:
    def __init__(self, cmd: list[str], cwd: Path, env: dict[str, str], proto: str = "2025-11-25"):
        self.proc = subprocess.Popen(
            cmd,
            cwd=str(cwd),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.stderr_lines: list[str] = []
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()
        self.next_id = 0
        resp, _ = self.request(
            "initialize",
            {
                "protocolVersion": proto,
                "capabilities": {},
                "clientInfo": {"name": "codaris-indep-bench", "version": "1.0"},
            },
            timeout=60.0,
        )
        if not resp or "result" not in resp:
            raise RuntimeError(f"MCP init failed for {cmd}: {resp} stderr={''.join(self.stderr_lines[-5:])}")
        self.notify("notifications/initialized")

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for raw in self.proc.stderr:
            self.stderr_lines.append(raw.decode("utf-8", "replace"))
            if len(self.stderr_lines) > 200:
                self.stderr_lines = self.stderr_lines[-100:]

    def notify(self, method: str, params: dict | None = None) -> None:
        msg: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        assert self.proc.stdin is not None
        self.proc.stdin.write((json.dumps(msg) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def _read_line(self, timeout: float) -> bytes | None:
        out: list[bytes] = []

        def _r() -> None:
            assert self.proc.stdout is not None
            out.append(self.proc.stdout.readline())

        t = threading.Thread(target=_r, daemon=True)
        t.start()
        t.join(timeout)
        if not out or not out[0]:
            return None
        return out[0]

    def request(self, method: str, params: dict | None = None, timeout: float = 120.0) -> tuple[dict | None, float]:
        self.next_id += 1
        req_id = self.next_id
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        assert self.proc.stdin is not None
        t0 = time.perf_counter()
        self.proc.stdin.write((json.dumps(msg) + "\n").encode("utf-8"))
        self.proc.stdin.flush()
        deadline = t0 + timeout
        while True:
            rem = max(0.1, deadline - time.perf_counter())
            line = self._read_line(rem)
            if line is None:
                return None, (time.perf_counter() - t0) * 1000.0
            try:
                parsed = json.loads(line.decode("utf-8", "replace"))
            except json.JSONDecodeError:
                continue
            # Ignore notifications interleaved before our response
            if parsed.get("id") == req_id:
                return parsed, (time.perf_counter() - t0) * 1000.0

    def call_tool(self, name: str, arguments: dict, timeout: float = 120.0) -> tuple[Any, str, float, bool]:
        resp, elapsed_ms = self.request("tools/call", {"name": name, "arguments": arguments}, timeout=timeout)
        if resp is None or "result" not in resp:
            return None, json.dumps(resp), elapsed_ms, True
        res = resp["result"]
        content = res.get("content") or []
        text = content[0].get("text", "") if content else ""
        try:
            payload = json.loads(text)
        except Exception:
            payload = None
        return payload, text, elapsed_ms, bool(res.get("isError"))

    def close(self) -> None:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except Exception:
            pass
        try:
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()
            try:
                self.proc.wait(timeout=5)
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Compiler Oracle 1: TypeScript Compiler API (Windows-safe forward-slash paths)
# ---------------------------------------------------------------------------

TS_ORACLE_MJS = r"""
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [, , tools, repoArg, listFile, out] = process.argv;
const tsDir = path.join(path.resolve(tools), "node_modules", "typescript");
const apiMod = await import(pathToFileURL(path.join(tsDir, "dist/api/sync/api.js")).href);
const astMod = await import(pathToFileURL(path.join(tsDir, "dist/ast/index.js")).href);
const isMod = await import(pathToFileURL(path.join(tsDir, "dist/ast/is.js")).href);
const pkgVer = JSON.parse(fs.readFileSync(path.join(tsDir, "package.json"), "utf8")).version;

const { API, SymbolFlags, TypeFlags, ScriptTarget, ModuleKind, ModuleResolutionKind, JsxEmit } = apiMod;
const { SyntaxKind: K, getNameOfDeclaration } = astMod;

const repoReal = fs.realpathSync(repoArg);
const normPath = (p) => path.resolve(p).replace(/\\/g, "/");
const normKey = (p) => normPath(p).toLowerCase();
const wantedRelList = fs.readFileSync(listFile, "utf8").split(/\r?\n/).filter(Boolean);
const wantedKeyToRel = new Map();
const wantedAbsList = [];
for (const r of wantedRelList) {
  const abs = normPath(path.join(repoReal, r));
  wantedKeyToRel.set(abs.toLowerCase(), r.replace(/\\/g, "/"));
  wantedAbsList.push(abs);
}
const relOf = (sfName) => wantedKeyToRel.get(normKey(sfName)) ?? null;

const isFn = (n) => n && (n.kind === K.ArrowFunction || n.kind === K.FunctionExpression);
const strip = (n) => {
  while (n && (n.kind === K.ParenthesizedExpression || n.kind === K.AsExpression || n.kind === K.SatisfiesExpression || n.kind === K.NonNullExpression || n.kind === K.TypeAssertionExpression)) {
    n = n.expression;
  }
  return n;
};
function lineCol(sf, pos) {
  const { line, character } = sf.getLineAndCharacterOfPosition(pos);
  const start = sf.getPositionOfLineAndCharacter(line, 0);
  return [line + 1, Buffer.byteLength(sf.text.slice(start, start + character), "utf8")];
}
function kindOf(d) {
  switch (d.kind) {
    case K.FunctionDeclaration: return "function";
    case K.MethodDeclaration: case K.MethodSignature: case K.GetAccessor: case K.SetAccessor: return "method";
    case K.Constructor: return "class";
    case K.ClassDeclaration: case K.ClassExpression: return "class";
    case K.InterfaceDeclaration: case K.TypeAliasDeclaration: case K.EnumDeclaration: return "type";
    case K.FunctionExpression: case K.ArrowFunction: return "function";
    case K.VariableDeclaration: { const v = strip(d.initializer); return isFn(v) ? "function" : v && v.kind === K.ClassExpression ? "class" : "variable"; }
    case K.PropertyAssignment: case K.PropertyDeclaration: return isFn(strip(d.initializer)) ? "method" : "property";
    case K.BinaryExpression: { const v = strip(d.right); return isFn(v) ? "function" : v && v.kind === K.ClassExpression ? "class" : "variable"; }
    default: return "variable";
  }
}
function nameNode(d) {
  if (d.kind === K.Constructor && d.parent) d = d.parent;
  const n = getNameOfDeclaration(d);
  if (n) return n;
  if (isFn(d) || d.kind === K.ClassExpression) {
    const p = d.parent;
    if (p && (p.kind === K.VariableDeclaration || p.kind === K.PropertyAssignment || p.kind === K.PropertyDeclaration)) return p.name;
    if (p && p.kind === K.BinaryExpression) return getNameOfDeclaration(p) ?? p.left;
  }
  return d;
}
function callersChain(sf, node) {
  const chain = [];
  for (let n = node.parent; n; n = n.parent) {
    let d = null;
    if (n.kind === K.FunctionDeclaration || n.kind === K.MethodDeclaration || n.kind === K.Constructor
      || n.kind === K.GetAccessor || n.kind === K.SetAccessor
      || n.kind === K.ClassDeclaration || n.kind === K.ClassExpression) {
      d = n;
    } else if (isFn(n)) {
      let p = n.parent;
      while (p && strip(p) === n) p = p.parent;
      if ((p && (p.kind === K.VariableDeclaration || p.kind === K.PropertyAssignment || p.kind === K.PropertyDeclaration || p.kind === K.BinaryExpression)) || n.name) {
        d = n;
      }
    }
    if (d) {
      const first = lineCol(sf, d.getStart(sf))[0];
      const last = lineCol(sf, d.end)[0];
      const named = d.kind === K.Constructor ? d : nameNode(d);
      const declLine = lineCol(sf, named.getStart(sf))[0];
      const nm = d.kind === K.Constructor ? "constructor" : (named.getText ? named.getText(sf).slice(0, 80) : "");
      chain.push([declLine, first, last, nm]);
    }
  }
  return chain;
}

const api = new API({ cwd: repoReal });
const result = { files: {}, decls: {}, compiler: "typescript " + pkgVer };
try {
  const plainOpts = {
    noEmit: true, allowJs: true, checkJs: false, skipLibCheck: true,
    target: ScriptTarget.ESNext, module: ModuleKind.ESNext,
    moduleResolution: ModuleResolutionKind.Bundler,
    strict: true, jsx: JsxEmit.Preserve, esModuleInterop: true,
    allowImportingTsExtensions: true, resolveJsonModule: true,
  };
  const prog = api.createProgram(wantedAbsList, plainOpts);
  const checker = prog.getProject().checker;

  const aliasCache = new Map();
  const handleTargetCache = new Map();

  function resolveAlias(sym) {
    if (!sym) return null;
    if (!(sym.flags & SymbolFlags.Alias)) return sym;
    if (aliasCache.has(sym.id)) return aliasCache.get(sym.id);
    let real = sym;
    try {
      real = checker.getAliasedSymbol(sym) ?? sym;
    } catch {
      real = sym;
    }
    aliasCache.set(sym.id, real);
    return real;
  }

  function handleToTarget(h) {
    if (!h) return null;
    const key = h.path + ":" + h.index;
    if (handleTargetCache.has(key)) return handleTargetCache.get(key);
    let r = relOf(h.path);
    if (!r || h.path.includes("/node_modules/")) {
      handleTargetCache.set(key, null);
      return null;
    }
    let res = null;
    try {
      const d = h.resolve();
      if (d) {
        const sf = d.getSourceFile();
        r = relOf(sf.fileName) ?? r;
        const n = nameNode(d);
        const [line, col] = lineCol(sf, n.getStart(sf));
        const endLine = lineCol(sf, d.end)[0];
        const nm = n.getText ? n.getText(sf).slice(0, 80) : "";
        res = [r, line, col, kindOf(d), nm, endLine];
      }
    } catch {
      res = null;
    }
    handleTargetCache.set(key, res);
    return res;
  }

  for (const absPath of wantedAbsList) {
    const sf = prog.getSourceFile(absPath);
    if (!sf) continue;
    const rel = relOf(sf.fileName);
    if (!rel) continue;

    const fileDecls = [];
    const callEntries = []; // { node, callNode, kind }
    const seenNodes = new Set();

    function calleeName(e) {
      e = strip(e);
      if (!e) return null;
      if (e.kind === K.Identifier) return e;
      if (e.kind === K.PropertyAccessExpression) return e.name;
      return null;
    }

    (function walk(n) {
      if (n.kind === K.FunctionDeclaration || n.kind === K.MethodDeclaration || n.kind === K.ClassDeclaration
        || n.kind === K.GetAccessor || n.kind === K.SetAccessor) {
        const nm = n.name?.getText?.(sf);
        if (nm) {
          fileDecls.push({
            line: lineCol(sf, n.name.getStart(sf))[0],
            start_line: lineCol(sf, n.getStart(sf))[0],
            end_line: lineCol(sf, n.end)[0],
            name: nm,
            kind: kindOf(n),
          });
        }
      } else if (n.kind === K.VariableDeclaration && n.name?.kind === K.Identifier && isFn(strip(n.initializer))) {
        fileDecls.push({
          line: lineCol(sf, n.name.getStart(sf))[0],
          start_line: lineCol(sf, n.getStart(sf))[0],
          end_line: lineCol(sf, n.end)[0],
          name: n.name.text,
          kind: "function",
        });
      }

      if (n.kind === K.CallExpression || n.kind === K.NewExpression || n.kind === K.TaggedTemplateExpression) {
        const expr = n.kind === K.TaggedTemplateExpression ? n.tag : n.expression;
        if (expr && expr.kind !== K.ImportKeyword) {
          const name = calleeName(expr);
          if (name && !seenNodes.has(name)) {
            seenNodes.add(name);
            callEntries.push({ node: name, callNode: n, kind: n.kind === K.NewExpression ? "new" : "call" });
          }
        }
      } else if (n.kind === K.Decorator && n.expression?.kind !== K.CallExpression) {
        const name = calleeName(n.expression);
        if (name && !seenNodes.has(name)) {
          seenNodes.add(name);
          callEntries.push({ node: name, callNode: n, kind: "decorator" });
        }
      }
      n.forEachChild(walk);
    })(sf);

    const nodes = callEntries.map((e) => e.node);
    const syms = nodes.length ? checker.getSymbolAtLocation(nodes) : [];

    const sites = [];
    for (let i = 0; i < callEntries.length; i++) {
      const { node, callNode, kind } = callEntries[i];
      const [line, col] = lineCol(sf, node.getStart(sf));
      let whole = node;
      while (whole.parent && whole.parent.kind === K.PropertyAccessExpression && whole.parent.name === whole) {
        whole = whole.parent;
      }
      const startLine = lineCol(sf, whole.getStart(sf))[0];
      const base = {
        line, col, start: startLine,
        name: node.text ?? node.getText?.(sf) ?? "",
        kind,
        callers: callersChain(sf, node),
      };

      let sym = syms[i];
      if (!sym) {
        sites.push({ ...base, status: "unknown" });
        continue;
      }
      sym = resolveAlias(sym);
      const declHandles = sym?.declarations ?? [];
      if (!declHandles.length) {
        sites.push({ ...base, status: "unknown" });
        continue;
      }
      const inside = [];
      for (const h of declHandles) {
        const t = handleToTarget(h);
        if (t && !inside.some((x) => x[0] === t[0] && x[1] === t[1])) inside.push(t);
      }
      if (!inside.length) {
        sites.push({ ...base, status: "external" });
        continue;
      }
      const entry = { ...base, status: "internal", targets: inside };
      // If target is a variable/property/param, check resolved call signature for underlying callable
      if (inside.every((t) => t[3] === "variable" || t[3] === "property")) {
        try {
          const sig = checker.getResolvedSignature(callNode);
          const sDecl = sig?.declaration;
          if (sDecl) {
            const st = handleToTarget(sDecl);
            if (st && ["function", "method", "class"].includes(st[3])) {
              entry.via = [st];
              entry.fixed = true;
            }
          }
        } catch {}
      }
      sites.push(entry);
    }

    const unknown = sites.filter((s) => s.status === "unknown").length;
    result.files[rel] = { sites, unknown };
    result.decls[rel] = fileDecls;
  }
} finally {
  api.close();
}

fs.writeFileSync(out, JSON.stringify(result));
const all = Object.values(result.files).flatMap((f) => f.sites);
console.log(path.basename(repoReal), "files", Object.keys(result.files).length, "calls", all.length,
  "internal", all.filter((s) => s.status === "internal").length,
  "unknown", all.filter((s) => s.status === "unknown").length);
"""


def run_ts_oracle(repo: Path, scope_files: list[str], out_path: Path) -> dict[str, Any]:
    if out_path.exists():
        return json.loads(out_path.read_text(encoding="utf-8"))
    script_path = STATE_ROOT / "ts_oracle.mjs"
    script_path.write_text(TS_ORACLE_MJS, encoding="utf-8")
    list_path = out_path.with_suffix(".files.txt")
    list_path.parent.mkdir(parents=True, exist_ok=True)
    list_path.write_text("\n".join(scope_files) + "\n", encoding="utf-8")
    t0 = time.perf_counter()
    res = subprocess.run(
        ["node", str(script_path), str(NODE_TOOLS_DIR), str(repo), str(list_path), str(out_path)],
        capture_output=True,
        text=True,
        check=True,
        timeout=180,
    )
    print(f"  [tsc oracle] {res.stdout.strip()} ({time.perf_counter() - t0:.1f}s)", flush=True)
    return json.loads(out_path.read_text(encoding="utf-8"))


# ---------------------------------------------------------------------------
# Compiler Oracle 2: Pyright LSP (Windows-safe URI decoding)
# ---------------------------------------------------------------------------


class PyrightLspServer:
    def __init__(self, repo: Path, python_exe: Path, extra_paths: list[str]):
        self.proc = subprocess.Popen(
            [str(PYRIGHT_LSP), "--stdio"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            cwd=str(repo),
        )
        self.settings = {
            "python": {
                "pythonPath": str(python_exe),
                "analysis": {
                    "extraPaths": extra_paths,
                    "diagnosticMode": "openFilesOnly",
                    "typeCheckingMode": "off",
                    "autoSearchPaths": True,
                    "useLibraryCodeForTypes": True,
                    "indexing": False,
                },
            },
            "pyright": {},
        }
        self.answers: queue.Queue = queue.Queue()
        self.next_id = 0
        threading.Thread(target=self._read, daemon=True).start()
        self.ask(
            "initialize",
            {
                "processId": os.getpid(),
                "rootUri": repo.resolve().as_uri(),
                "workspaceFolders": [{"uri": repo.resolve().as_uri(), "name": repo.name}],
                "capabilities": {
                    "workspace": {"configuration": True, "workspaceFolders": True},
                    "textDocument": {"definition": {"linkSupport": False}},
                    "general": {"positionEncodings": ["utf-16"]},
                },
            },
        )
        self.wait(1)
        self.tell("initialized", {})
        self.tell("workspace/didChangeConfiguration", {"settings": self.settings})

    def _write(self, msg: dict) -> None:
        body = json.dumps({"jsonrpc": "2.0", **msg}).encode("utf-8")
        assert self.proc.stdin is not None
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def ask(self, method: str, params: dict) -> int:
        self.next_id += 1
        self._write({"id": self.next_id, "method": method, "params": params})
        return self.next_id

    def tell(self, method: str, params: dict) -> None:
        self._write({"method": method, "params": params})

    def _read(self) -> None:
        assert self.proc.stdout is not None
        stream = self.proc.stdout
        while True:
            size = 0
            while True:
                line = stream.readline()
                if line in (b"\r\n", b"\n", b""):
                    break
                if line.lower().startswith(b"content-length:"):
                    size = int(line.split(b":")[1].strip())
            if not size:
                self.answers.put(None)
                return
            message = json.loads(stream.read(size).decode("utf-8", "replace"))
            if "method" in message and "id" in message:
                wanted = message["params"].get("items", []) if message["method"] == "workspace/configuration" else []
                found = []
                for item in wanted:
                    at: Any = self.settings
                    for part in (item.get("section") or "").split("."):
                        at = at.get(part, {}) if isinstance(at, dict) else {}
                    found.append(at)
                self._write({"id": message["id"], "result": found if message["method"] == "workspace/configuration" else None})
            elif "id" in message:
                self.answers.put(message)

    def wait(self, count: int) -> dict[int, Any]:
        out = {}
        for _ in range(count):
            msg = self.answers.get(timeout=300)
            if msg is None:
                raise RuntimeError("pyright-langserver stopped unexpectedly")
            out[msg["id"]] = msg.get("result")
        return out

    def close(self) -> None:
        try:
            self.proc.kill()
            self.proc.wait(timeout=5)
        except Exception:
            pass


def uri_to_local_path(uri: str) -> Path:
    parsed = urlparse(uri)
    raw_path = url2pathname(unquote(parsed.path))
    return Path(raw_path)


def run_pyright_oracle(repo: Path, scope_files: list[str], out_path: Path) -> dict[str, Any]:
    if out_path.exists():
        return json.loads(out_path.read_text(encoding="utf-8"))
    t0 = time.perf_counter()
    repo_res = repo.resolve()
    texts: dict[str, str] = {}
    trees: dict[str, ast.AST] = {}
    decls_at: dict[str, dict[tuple[int, int], tuple[str, str, int, int]]] = {}
    file_decls: dict[str, list[dict[str, Any]]] = {}

    for rel in scope_files:
        try:
            txt = (repo_res / rel).read_text(encoding="utf-8")
            tree = ast.parse(txt)
        except Exception:
            continue
        texts[rel] = txt
        trees[rel] = tree
        lines = txt.split("\n")
        dmap: dict[tuple[int, int], tuple[str, str, int, int]] = {}
        dlist: list[dict[str, Any]] = []

        def visit_decl(node: ast.AST, parent_kind: str) -> None:
            for child in ast.iter_child_nodes(node):
                if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    row = child.lineno
                    kw = "class " if isinstance(child, ast.ClassDef) else "def "
                    kw_idx = lines[row - 1].find(kw, child.col_offset)
                    col = lines[row - 1].find(child.name, kw_idx + len(kw)) if kw_idx >= 0 else child.col_offset
                    kind = "class" if isinstance(child, ast.ClassDef) else ("method" if parent_kind == "class" else "function")
                    first = min([d.lineno for d in child.decorator_list] + [child.lineno])
                    end_l = getattr(child, "end_lineno", row) or row
                    dmap[(row, col)] = (kind, child.name, first, end_l)
                    dlist.append({"line": row, "start_line": first, "end_line": end_l, "name": child.name, "kind": kind})
                    visit_decl(child, "class" if kind == "class" else "function")
                else:
                    visit_decl(child, parent_kind)

        visit_decl(tree, "module")
        decls_at[rel] = dmap
        file_decls[rel] = dlist

    extra = [str(repo_res / d) for d in ("src", "lib") if (repo_res / d).is_dir()]
    server = PyrightLspServer(repo_res, VENV_PY, extra)
    result: dict[str, Any] = {"files": {}, "decls": file_decls, "compiler": "pyright"}

    def decode_answer(found: Any) -> dict[str, Any]:
        items = [found] if isinstance(found, dict) else (found or [])
        if not items:
            return {"status": "unknown"}
        inside, seen = [], set()
        for one in items:
            uri = one.get("uri", "")
            start = one["range"]["start"]
            try:
                p = uri_to_local_path(uri).resolve()
                rel = p.relative_to(repo_res).as_posix()
            except Exception:
                continue
            if rel not in texts:
                continue
            line_str = texts[rel].split("\n")[start["line"]] if texts[rel] else ""
            col_bytes = len(line_str.encode("utf-16-le")[: 2 * start["character"]].decode("utf-16-le", "ignore").encode("utf-8"))
            col_chars = len(line_str.encode("utf-8")[:col_bytes].decode("utf-8", "ignore"))
            info = decls_at[rel].get((start["line"] + 1, col_chars))
            if info:
                kind, nm, _, end_l = info
            else:
                kind = "module" if start["line"] == 0 and start["character"] == 0 else "variable"
                nm = ""
                end_l = start["line"] + 1
            t = [rel, start["line"] + 1, col_bytes, kind, nm, end_l]
            key = (t[0], t[1])
            if key not in seen:
                seen.add(key)
                inside.append(t)
        return {"status": "internal", "targets": inside} if inside else {"status": "external"}

    try:
        for rel, tree in trees.items():
            txt = texts[rel]
            lines = txt.split("\n")
            uri = (repo_res / rel).as_uri()
            sites: list[dict[str, Any]] = []
            done: set[int] = set()

            def end_of(node: ast.expr) -> tuple[int, int, str] | None:
                if isinstance(node, ast.Name):
                    return node.lineno, node.col_offset, node.id
                if isinstance(node, ast.Attribute) and node.end_lineno and node.end_col_offset is not None:
                    return node.end_lineno, max(0, node.end_col_offset - len(node.attr.encode("utf-8"))), node.attr
                return None

            def walk(node: ast.AST, chain: list) -> None:
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    first = min([d.lineno for d in node.decorator_list] + [node.lineno])
                    inner = [[node.lineno, first, getattr(node, "end_lineno", node.lineno) or node.lineno, node.name], *chain]
                    for dec in node.decorator_list:
                        at = end_of(dec)
                        if at:
                            sites.append({"line": at[0], "col": at[1], "start": dec.lineno, "name": at[2], "kind": "decorator", "callers": chain})
                            done.add(id(dec))
                        walk(dec, chain)
                    for field, val in ast.iter_fields(node):
                        if field == "decorator_list":
                            continue
                        outside = field in ("bases", "keywords", "args", "returns", "type_params")
                        for ch in (val if isinstance(val, list) else [val]):
                            if isinstance(ch, ast.AST):
                                walk(ch, chain if outside else inner)
                    return
                if isinstance(node, ast.Call):
                    at = end_of(node.func)
                    if at:
                        sites.append({"line": at[0], "col": at[1], "start": node.lineno, "name": at[2], "kind": "call", "callers": chain})
                        done.add(id(node.func))
                for ch in ast.iter_child_nodes(node):
                    walk(ch, chain)

            walk(tree, [])
            server.tell("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": txt}})
            for start_idx in range(0, len(sites), 400):
                batch = sites[start_idx: start_idx + 400]
                req_map = {}
                for site in batch:
                    row_s = lines[site["line"] - 1]
                    ch16 = len(row_s.encode("utf-8")[: site["col"]].decode("utf-8", "ignore").encode("utf-16-le")) // 2
                    rid = server.ask("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": site["line"] - 1, "character": ch16}})
                    req_map[rid] = site
                for rid, found in server.wait(len(batch)).items():
                    req_map[rid].update(decode_answer(found))
            server.tell("textDocument/didClose", {"textDocument": {"uri": uri}})
            unknown = sum(1 for s in sites if s.get("status") == "unknown")
            result["files"][rel] = {"sites": sites, "unknown": unknown}
    finally:
        server.close()

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(result), encoding="utf-8")
    all_s = [s for f in result["files"].values() for s in f["sites"]]
    print(
        f"  [pyright oracle] {repo.name} files {len(result['files'])} calls {len(all_s)} "
        f"internal {sum(s['status']=='internal' for s in all_s)} unknown {sum(s['status']=='unknown' for s in all_s)} "
        f"({time.perf_counter() - t0:.1f}s)",
        flush=True,
    )
    return result


# ---------------------------------------------------------------------------
# Build Oracle Ground-Truth Call Graph & Sample Targets + Multi-Hop Chains
# ---------------------------------------------------------------------------


class OracleGraph:
    def __init__(self, raw: dict[str, Any], scope_files: set[str]):
        self.raw = raw
        self.scope_files = scope_files
        self.decls: dict[tuple[str, int], dict[str, Any]] = {}
        self.file_decls: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for rel, dlist in raw.get("decls", {}).items():
            if rel not in scope_files:
                continue
            for d in dlist:
                info = {
                    "file": rel,
                    "line": int(d["line"]),
                    "start_line": int(d.get("start_line", d["line"])),
                    "end_line": int(d.get("end_line", d["line"])),
                    "name": d["name"],
                    "kind": d["kind"],
                }
                self.decls[(rel, info["line"])] = info
                self.file_decls[rel].append(info)

        # Name counts across scope to identify overloaded/ambiguous names
        self.name_counts = Counter(d["name"] for d in self.decls.values())

        # Caller edges: target_key -> list of call-site records
        # Each record: {caller_file, call_line, call_start, chain: [(decl_line, start, end, name), ...], name}
        self.target_sites: dict[tuple[str, int], list[dict[str, Any]]] = defaultdict(list)
        # Directed callable graph for multi-hop chains: caller_key -> set of callee_key
        self.adj: dict[tuple[str, int], set[tuple[str, int]]] = defaultdict(set)
        self.rev_adj: dict[tuple[str, int], set[tuple[str, int]]] = defaultdict(set)
        # Sites by (file, line) for unjudged/unknown checking
        self.sites_by_line: dict[tuple[str, int], list[dict[str, Any]]] = defaultdict(list)

        for rel, fdata in raw.get("files", {}).items():
            if rel not in scope_files:
                continue
            for site in fdata.get("sites", []):
                self.sites_by_line[(rel, site["line"])].append(site)
                if site.get("start") and site["start"] != site["line"]:
                    self.sites_by_line[(rel, site["start"])].append(site)
                if site.get("status") != "internal":
                    continue
                targets = list(site.get("targets", []))
                if site.get("fixed") and site.get("via"):
                    targets += site["via"]
                callable_targets = [t for t in targets if t[3] in CALLABLE_KINDS and t[0] in scope_files]
                if not callable_targets:
                    continue
                chain = site.get("callers") or []
                for t in callable_targets:
                    tkey = (t[0], int(t[1]))
                    if tkey not in self.decls:
                        self.decls[tkey] = {
                            "file": t[0],
                            "line": int(t[1]),
                            "start_line": int(t[1]),
                            "end_line": int(t[5]) if len(t) > 5 else int(t[1]),
                            "name": t[4] if len(t) > 4 and t[4] else site["name"],
                            "kind": t[3],
                        }
                        self.file_decls[t[0]].append(self.decls[tkey])
                    self.target_sites[tkey].append(
                        {
                            "caller_file": rel,
                            "call_line": int(site["line"]),
                            "call_start": int(site.get("start", site["line"])),
                            "chain": chain,
                            "call_name": site["name"],
                        }
                    )
                    # Add directed edge from innermost enclosing named callable (skip constructors/classes if a method/fn encloses)
                    if chain:
                        inner = chain[0]
                        ckey = (rel, int(inner[0]))
                        if ckey not in self.decls and inner[3]:
                            self.decls[ckey] = {
                                "file": rel,
                                "line": int(inner[0]),
                                "start_line": int(inner[1]),
                                "end_line": int(inner[2]),
                                "name": inner[3],
                                "kind": "function",
                            }
                            self.file_decls[rel].append(self.decls[ckey])
                        if ckey != tkey and ckey in self.decls:
                            self.adj[ckey].add(tkey)
                            self.rev_adj[tkey].add(ckey)

        # Precompute enclosing function spans per file for mapping line-only tools (rg, sg)
        for rel in self.file_decls:
            self.file_decls[rel].sort(key=lambda d: (d["start_line"], -(d["end_line"] - d["start_line"])))

    def enclosing_decl(self, rel: str, line: int) -> tuple[str, int]:
        """Innermost declared callable spanning `line`, or (rel, 0) for module-level."""
        best = None
        best_span = 10**9
        for d in self.file_decls.get(rel, []):
            if d["start_line"] <= line <= d["end_line"]:
                span = d["end_line"] - d["start_line"]
                if span < best_span:
                    best = d
                    best_span = span
        return (rel, best["line"]) if best else (rel, 0)

    def caller_edges_for_target(self, tkey: tuple[str, int]) -> dict[tuple[str, int], list[dict[str, Any]]]:
        """Unique ground-truth enclosing caller edges for target `tkey`, keyed by (caller_file, inner_decl_line)."""
        edges: dict[tuple[str, int], list[dict[str, Any]]] = defaultdict(list)
        for s in self.target_sites.get(tkey, []):
            inner_line = int(s["chain"][0][0]) if s["chain"] else 0
            edges[(s["caller_file"], inner_line)].append(s)
        return edges

    def sample_targets(self, count: int, seed: int) -> list[dict[str, Any]]:
        rng = random.Random(seed)
        cands = []
        for tkey, sites in sorted(self.target_sites.items()):
            d = self.decls.get(tkey)
            if not d or not d["name"] or d["name"] in ("constructor", "__init__", "__new__", ""):
                continue
            # Require valid identifier name
            if not re.match(r"^[A-Za-z_$#][A-Za-z0-9_$#]*$", d["name"]):
                continue
            edges = self.caller_edges_for_target(tkey)
            if not edges:
                continue
            has_cross = any(cf != tkey[0] for cf, _ in edges)
            is_method = d["kind"] == "method"
            is_overloaded = self.name_counts[d["name"]] > 1
            cands.append(
                {
                    "file": tkey[0],
                    "line": tkey[1],
                    "start_line": d["start_line"],
                    "end_line": d["end_line"],
                    "name": d["name"],
                    "kind": d["kind"],
                    "gt_caller_edges": len(edges),
                    "gt_call_sites": len(sites),
                    "has_cross_file": has_cross,
                    "is_method": is_method,
                    "is_overloaded": is_overloaded,
                }
            )
        hard = [c for c in cands if c["is_overloaded"] or (c["has_cross_file"] and c["is_method"])]
        cross = [c for c in cands if c not in hard and c["has_cross_file"]]
        rest = [c for c in cands if c not in hard and c not in cross]
        rng.shuffle(hard)
        rng.shuffle(cross)
        rng.shuffle(rest)
        picked = hard[: count // 2] + cross[: count // 3]
        need = count - len(picked)
        pool = hard[count // 2:] + cross[count // 3:] + rest
        rng.shuffle(pool)
        picked.extend(pool[:need])
        return picked[:count]

    def sample_chains(self, count: int, seed: int) -> list[dict[str, Any]]:
        """Sample compiler-verified shortest chains of length 2, 3, or 4 hops (A -> ... -> Z)."""
        rng = random.Random(seed + 101)
        nodes = [
            k
            for k in sorted(self.adj.keys())
            if k in self.decls
            and self.decls[k]["name"]
            and re.match(r"^[A-Za-z_$#][A-Za-z0-9_$#]*$", self.decls[k]["name"])
            and self.decls[k]["name"] not in ("constructor", "__init__", "__new__")
        ]
        rng.shuffle(nodes)
        by_hops: dict[int, list[list[tuple[str, int]]]] = {2: [], 3: [], 4: []}
        used_pairs: set[tuple[tuple[str, int], tuple[str, int]]] = set()

        for start in nodes:
            if all(len(v) >= count for v in by_hops.values()):
                break
            # BFS up to depth 4
            q = deque([(start, [start])])
            visited = {start}
            while q:
                curr, path = q.popleft()
                depth = len(path) - 1
                if depth >= 4:
                    continue
                for nxt in sorted(self.adj.get(curr, ())):
                    if nxt in visited:
                        continue
                    nd = self.decls.get(nxt)
                    if not nd or not nd["name"] or not re.match(r"^[A-Za-z_$#][A-Za-z0-9_$#]*$", nd["name"]):
                        continue
                    if nd["name"] in ("constructor", "__init__", "__new__"):
                        continue
                    visited.add(nxt)
                    npath = path + [nxt]
                    ndepth = len(npath) - 1
                    if ndepth in (2, 3, 4) and (start, nxt) not in used_pairs:
                        # Prefer cross-file chains
                        if len(by_hops[ndepth]) < count * 2:
                            by_hops[ndepth].append(npath)
                            used_pairs.add((start, nxt))
                    if ndepth < 4:
                        q.append((nxt, npath))

        # Sort each bucket to prioritize cross-file chains, then balance 2/3/4 hops
        chosen: list[list[tuple[str, int]]] = []
        quotas = {2: 9, 3: 8, 4: 8}
        for h in (2, 3, 4):
            bucket = by_hops[h]
            rng.shuffle(bucket)
            bucket.sort(key=lambda p: len({x[0] for x in p}), reverse=True)
            chosen.extend(bucket[: quotas[h]])
        # Top up if any bucket had fewer than quota
        if len(chosen) < count:
            leftovers = [p for h in (2, 3, 4) for p in by_hops[h] if p not in chosen]
            rng.shuffle(leftovers)
            chosen.extend(leftovers[: count - len(chosen)])

        out = []
        for path in chosen[:count]:
            out.append(
                {
                    "hops": len(path) - 1,
                    "cross_file": len({x[0] for x in path}) > 1,
                    "from": {
                        "file": path[0][0],
                        "line": path[0][1],
                        "start_line": self.decls[path[0]]["start_line"],
                        "end_line": self.decls[path[0]]["end_line"],
                        "name": self.decls[path[0]]["name"],
                    },
                    "to": {
                        "file": path[-1][0],
                        "line": path[-1][1],
                        "start_line": self.decls[path[-1]]["start_line"],
                        "end_line": self.decls[path[-1]]["end_line"],
                        "name": self.decls[path[-1]]["name"],
                    },
                    "chain": [
                        {"file": k[0], "line": k[1], "name": self.decls[k]["name"]}
                        for k in path
                    ],
                }
            )
        return out


# ---------------------------------------------------------------------------
# Matching & Grading Helpers
# ---------------------------------------------------------------------------


def caller_matches_site(pred_file: str, pred_caller_line: int, site: dict[str, Any]) -> bool:
    """Does predicted enclosing caller (pred_file, pred_caller_line) match any enclosing level of `site`?"""
    if pred_file != site["caller_file"]:
        return False
    chain = site.get("chain") or []
    if not chain:
        return pred_caller_line <= 1
    for decl_line, start_line, end_line, _ in chain:
        lo = min(decl_line, start_line) - 2
        hi = max(decl_line, end_line) + 1
        if lo <= pred_caller_line <= hi:
            return True
    return False


def grade_target_callers(
    oracle: OracleGraph,
    target: dict[str, Any],
    pred_callers: set[tuple[str, int]],
    pred_sites: set[tuple[str, int]] | None = None,
) -> dict[str, int]:
    """Grade predicted caller edges (caller_file, caller_fn_line) for one target."""
    tkey = (target["file"], target["line"])
    gt_edges = oracle.caller_edges_for_target(tkey)
    gt_sites = oracle.target_sites.get(tkey, [])

    # Filter predictions to oracle scope files
    scoped_pred = {(f, l) for (f, l) in pred_callers if f in oracle.scope_files}

    # Recall: how many GT caller edges are matched by at least one predicted caller
    gt_matched = 0
    for (_, _), sites in gt_edges.items():
        if any(caller_matches_site(pf, pl, s) for pf, pl in scoped_pred for s in sites):
            gt_matched += 1

    # Precision: how many predicted callers actually contain a compiler-verified call to `target`
    # Exclude unjudged predicted callers ONLY if the caller contains a call of target["name"] with status=="unknown"
    pred_tp = 0
    pred_judged = 0
    for pf, pl in scoped_pred:
        if any(caller_matches_site(pf, pl, s) for s in gt_sites):
            pred_tp += 1
            pred_judged += 1
        else:
            # Check if this predicted caller has an unjudged/unknown call of the same name
            unjudged = False
            for site in oracle.raw["files"].get(pf, {}).get("sites", []):
                if site.get("name") == target["name"] and (site.get("status") == "unknown" or site.get("any")):
                    if caller_matches_site(pf, pl, {"caller_file": pf, "chain": site.get("callers") or []}):
                        unjudged = True
                        break
            if not unjudged:
                pred_judged += 1

    res = {
        "edge_gt": len(gt_edges),
        "edge_gt_hit": gt_matched,
        "edge_pred_judged": pred_judged,
        "edge_pred_tp": pred_tp,
    }

    if pred_sites is not None:
        scoped_ps = {(f, l) for (f, l) in pred_sites if f in oracle.scope_files}
        gt_site_lines = {(s["caller_file"], s["call_line"]) for s in gt_sites}
        gt_site_starts = {(s["caller_file"], s["call_start"]) for s in gt_sites}
        site_gt_hit = sum(1 for s in gt_sites if (s["caller_file"], s["call_line"]) in scoped_ps or (s["caller_file"], s["call_start"]) in scoped_ps)
        site_tp = 0
        site_judged = 0
        for pf, pl in scoped_ps:
            if (pf, pl) in gt_site_lines or (pf, pl) in gt_site_starts:
                site_tp += 1
                site_judged += 1
            else:
                at_line = oracle.sites_by_line.get((pf, pl), [])
                if any(s.get("name") == target["name"] and (s.get("status") == "unknown" or s.get("any")) for s in at_line):
                    continue
                site_judged += 1
        res.update(
            {
                "site_gt": len(gt_sites),
                "site_gt_hit": site_gt_hit,
                "site_pred_judged": site_judged,
                "site_pred_tp": site_tp,
            }
        )
    return res


def decl_matches(f1: str, l1: int, end1: int, f2: str, l2: int, end2: int) -> bool:
    if f1 != f2:
        return False
    return (l1 - 3 <= l2 <= max(l1, end1) + 2) or (l2 - 3 <= l1 <= max(l2, end2) + 2)


# ---------------------------------------------------------------------------
# Competitor 1: Codaris v0.3.0 (warm MCP)
# ---------------------------------------------------------------------------


def eval_codaris_typed(
    repo_key: str,
    repo: Path,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
    chains: list[dict[str, Any]],
) -> dict[str, Any]:
    state_dir = STATE_ROOT / "codaris" / repo_key
    shutil.rmtree(state_dir, ignore_errors=True)
    state_dir.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, "LOCALAPPDATA": str(state_dir), "XDG_CACHE_HOME": str(state_dir)}

    t0 = time.perf_counter()
    subprocess.run([str(CODARIS_EXE), "index"], cwd=str(repo), env=env, check=True, capture_output=True, timeout=180)
    index_s = round(time.perf_counter() - t0, 3)

    client = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo, env=env, proto="2025-11-25")
    caller_times: list[float] = []
    path_times: list[float] = []
    inv_times: list[float] = []
    slow_queries: list[dict[str, Any]] = []

    totals = Counter()
    possible_rows_seen = 0
    resolved_targets = 0

    try:
        # 1. Caller queries
        for idx, tgt in enumerate(targets):
            sym = f"{tgt['file']}:{tgt['line']}"
            payload, _, ms, is_err = client.call_tool(
                "codaris_trace",
                {"symbol": sym, "relationship": "callers", "limit": 5000, "format": "json"},
                timeout=120.0,
            )
            caller_times.append(ms)
            slow_queries.append({"op": "trace_callers", "idx": idx, "query": sym, "ms": round(ms, 2)})
            pred_callers: set[tuple[str, int]] = set()
            pred_sites: set[tuple[str, int]] = set()
            if not is_err and isinstance(payload, dict):
                if payload.get("definitions"):
                    resolved_targets += 1
                for row in payload.get("rows", []):
                    tier = row.get("tier")
                    if tier in ("inferred", "compiler"):
                        rpath = norm_rel(row["path"])
                        rline = int(row["line"])
                        pred_sites.add((rpath, rline))
                        frm = row.get("from")
                        if frm and frm.get("path"):
                            pred_callers.add((norm_rel(frm["path"]), int(frm["line"])))
                        else:
                            pred_callers.add((rpath, 0))
                    else:
                        possible_rows_seen += 1
            g = grade_target_callers(oracle, tgt, pred_callers, pred_sites)
            totals.update(g)

        # 2. Multi-hop chains: codaris_trace(path) + codaris_investigate
        trace_path_hits = 0
        trace_path_exact = 0
        inv_hits = 0
        inv_exact = 0
        false_complete = 0
        inv_misses = 0
        inv_searched_true_total = 0

        for idx, ch in enumerate(chains):
            frm = f"{ch['from']['file']}:{ch['from']['line']}"
            to = f"{ch['to']['file']}:{ch['to']['line']}"
            depth = min(8, ch["hops"] + 1)

            # codaris_trace(path)
            p_trace, _, ms_p, err_p = client.call_tool(
                "codaris_trace",
                {"from": frm, "symbol": to, "relationship": "path", "depth": depth, "format": "json"},
                timeout=120.0,
            )
            path_times.append(ms_p)
            slow_queries.append({"op": "trace_path", "idx": idx, "query": f"{frm}->{to}", "ms": round(ms_p, 2)})
            if not err_p and isinstance(p_trace, dict):
                rows = [r for r in p_trace.get("rows", []) if r.get("tier") in ("inferred", "compiler")]
                if rows:
                    trace_path_hits += 1
                    # Verify hop count and endpoints form a connected chain
                    first_from = rows[0].get("from") or {}
                    last_tos = rows[-1].get("to") or []
                    start_ok = decl_matches(
                        norm_rel(first_from.get("path", "")),
                        int(first_from.get("line", 0)),
                        int(first_from.get("end_line", 0)),
                        ch["from"]["file"],
                        ch["from"]["line"],
                        ch["from"]["end_line"],
                    )
                    end_ok = any(
                        decl_matches(
                            norm_rel(t.get("path", "")),
                            int(t.get("line", 0)),
                            int(t.get("end_line", 0)),
                            ch["to"]["file"],
                            ch["to"]["line"],
                            ch["to"]["end_line"],
                        )
                        for t in last_tos
                    )
                    if start_ok and end_ok and len(rows) <= depth:
                        trace_path_exact += 1

            # codaris_investigate
            p_inv, _, ms_i, err_i = client.call_tool(
                "codaris_investigate",
                {"from": frm, "to": to, "depth": depth, "format": "json"},
                timeout=120.0,
            )
            inv_times.append(ms_i)
            slow_queries.append({"op": "investigate", "idx": idx, "query": f"{frm}->{to}", "ms": round(ms_i, 2)})
            if not err_i and isinstance(p_inv, dict):
                paths = p_inv.get("paths") or []
                searched_all = bool(p_inv.get("searched_every_known_step"))
                if searched_all:
                    inv_searched_true_total += 1
                if paths:
                    inv_hits += 1
                    # Check if any returned path connects from -> to with inferred/compiler hops
                    for path_obj in paths:
                        hops = path_obj.get("hops") or []
                        if not hops:
                            continue
                        h0 = hops[0].get("from") or {}
                        hlast = hops[-1].get("to") or {}
                        if decl_matches(
                            norm_rel(h0.get("path", "")),
                            int(h0.get("line", 0)),
                            int(h0.get("end_line", 0)),
                            ch["from"]["file"],
                            ch["from"]["line"],
                            ch["from"]["end_line"],
                        ) and decl_matches(
                            norm_rel(hlast.get("path", "")),
                            int(hlast.get("line", 0)),
                            int(hlast.get("end_line", 0)),
                            ch["to"]["file"],
                            ch["to"]["line"],
                            ch["to"]["end_line"],
                        ):
                            inv_exact += 1
                            break
                else:
                    inv_misses += 1
                    if searched_all:
                        false_complete += 1
            else:
                inv_misses += 1
    finally:
        client.close()

    all_times = caller_times + path_times + inv_times
    warm_caller_times = caller_times[1:] if len(caller_times) > 1 else caller_times
    slow_queries.sort(key=lambda x: x["ms"], reverse=True)

    return {
        "index_seconds": index_s,
        "targets_resolved": resolved_targets,
        "targets_total": len(targets),
        "possible_tier_rows_excluded": possible_rows_seen,
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "caller_site": prf1(totals["site_pred_tp"], totals["site_pred_judged"], totals["site_gt_hit"], totals["site_gt"]),
        "multi_hop": {
            "total_chains": len(chains),
            "trace_path_recovered": trace_path_hits,
            "trace_path_exact_endpoints": trace_path_exact,
            "trace_path_accuracy": round(trace_path_exact / len(chains), 4) if chains else 0.0,
            "investigate_recovered": inv_hits,
            "investigate_exact_endpoints": inv_exact,
            "investigate_accuracy": round(inv_exact / len(chains), 4) if chains else 0.0,
            "false_completeness_count": false_complete,
            "false_completeness_rate": round(false_complete / len(chains), 4) if chains else 0.0,
            "false_completeness_among_misses": round(false_complete / inv_misses, 4) if inv_misses else 0.0,
            "investigate_misses": inv_misses,
            "searched_every_known_step_true": inv_searched_true_total,
        },
        "latency": {
            "callers_all": latency_stats(caller_times),
            "callers_warm_after_first": latency_stats(warm_caller_times),
            "first_query_ms": round(caller_times[0], 3) if caller_times else None,
            "trace_path": latency_stats(path_times),
            "investigate": latency_stats(inv_times),
            "combined_all": latency_stats(all_times),
            "top_5_slowest": slow_queries[:5],
        },
    }


# ---------------------------------------------------------------------------
# Competitor 2: codebase-memory-mcp v0.13.0 (warm MCP + SQLite node lookup)
# ---------------------------------------------------------------------------


def _cbm_match_node(
    nodes_by_file: dict[str, list[dict[str, Any]]], file_rel: str, line: int, end_line: int, name: str
) -> dict[str, Any] | None:
    cands = nodes_by_file.get(file_rel, [])
    # First try exact name + overlapping line span
    for n in cands:
        if n["name"] == name and decl_matches(file_rel, n["start_line"], n["end_line"], file_rel, line, end_line):
            return n
    # Next try closest line with matching name
    same_name = [n for n in cands if n["name"] == name]
    if same_name:
        best = min(same_name, key=lambda n: abs(n["start_line"] - line))
        if abs(best["start_line"] - line) <= 15:
            return best
    # Fallback: closest callable covering line
    covering = [n for n in cands if n["start_line"] - 2 <= line <= max(n["start_line"], n["end_line"]) + 2]
    if covering:
        return min(covering, key=lambda n: abs(n["start_line"] - line))
    return None


def eval_cbm_typed(
    repo_key: str,
    repo: Path,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
    chains: list[dict[str, Any]],
) -> dict[str, Any]:
    base = STATE_ROOT / "cbm" / repo_key
    shutil.rmtree(base, ignore_errors=True)
    cache = base / "cache"
    rt = base / "runtime"
    cache.mkdir(parents=True, exist_ok=True)
    rt.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, "CBM_CACHE_DIR": str(cache), "CBM_RUNTIME_DIR": str(rt)}

    client = SimpleMcpClient([str(CBM_EXE)], cwd=repo, env=env, proto="2024-11-05")
    try:
        t0 = time.perf_counter()
        idx_payload, idx_text, _, idx_err = client.call_tool(
            "index_repository", {"repo_path": str(repo)}, timeout=300.0
        )
        index_s = round(time.perf_counter() - t0, 3)
        if idx_err or not isinstance(idx_payload, dict) or not idx_payload.get("project"):
            return {"error": f"cbm index_repository failed: {idx_text[:400]}", "index_seconds": index_s}
        project = idx_payload["project"]

        # Load node map + edge strategies from CBM's SQLite database
        dbs = [p for p in cache.rglob("*.db") if p.name not in ("_config.db", "activity.db")]
        if not dbs:
            return {"error": "cbm sqlite db not found after indexing", "index_seconds": index_s}
        db_path = max(dbs, key=lambda p: p.stat().st_size)
        conn = sqlite3.connect(str(db_path))
        nodes_by_qn: dict[str, dict[str, Any]] = {}
        nodes_by_file: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for nid, label, name, qn, fpath, sline, eline in conn.execute(
            "SELECT id, label, name, qualified_name, file_path, start_line, end_line FROM nodes"
        ):
            if not fpath:
                continue
            rel = norm_rel(fpath, repo)
            info = {
                "id": nid,
                "label": label,
                "name": name or "",
                "qn": qn or "",
                "file": rel,
                "start_line": int(sline or 0),
                "end_line": int(eline or sline or 0),
            }
            if qn:
                nodes_by_qn[qn] = info
            if label not in ("File", "Module", "Folder", "Package"):
                nodes_by_file[rel].append(info)

        # Record edge strategies used by CBM (e.g. ast vs lsp vs heuristic)
        strat_counts: Counter = Counter()
        for (props,) in conn.execute("SELECT properties FROM edges WHERE type IN ('CALLS', 'DECORATES')"):
            try:
                d = json.loads(props or "{}")
                strat_counts[str(d.get("strategy", "unknown"))] += 1
            except Exception:
                strat_counts["parse_error"] += 1
        conn.close()

        caller_times: list[float] = []
        path_times: list[float] = []
        slow_queries: list[dict[str, Any]] = []
        totals = Counter()
        resolved_targets = 0

        # 1. Caller queries via warm MCP trace_path(direction="inbound", depth=1)
        for idx, tgt in enumerate(targets):
            node = _cbm_match_node(nodes_by_file, tgt["file"], tgt["line"], tgt["end_line"], tgt["name"])
            pred_callers: set[tuple[str, int]] = set()
            if node is not None:
                resolved_targets += 1
                payload, _, ms, is_err = client.call_tool(
                    "trace_path",
                    {
                        "project": project,
                        "function_name": node["qn"],
                        "direction": "inbound",
                        "depth": 1,
                        "limit": 500,
                        "include_tests": True,
                        "format": "json",
                    },
                    timeout=60.0,
                )
                caller_times.append(ms)
                slow_queries.append({"op": "trace_inbound", "idx": idx, "query": node["qn"], "ms": round(ms, 2)})
                if not is_err and isinstance(payload, dict):
                    callers_obj = payload.get("callers") or {}
                    for grp in callers_obj.get("groups", []):
                        prefix = grp.get("qn_prefix", "")
                        for row in grp.get("rows", []):
                            cname = row[0]
                            cqn = f"{prefix}.{cname}" if prefix else cname
                            cn = nodes_by_qn.get(cqn)
                            if cn:
                                cline = 0 if cn["label"] in ("File", "Module") else cn["start_line"]
                                pred_callers.add((cn["file"], cline))
            g = grade_target_callers(oracle, tgt, pred_callers, None)
            totals.update(g)

        # 2. Multi-hop queries via warm MCP trace_path(direction="outbound", depth=d+1)
        path_hits = 0
        resolved_chains = 0
        for idx, ch in enumerate(chains):
            a_node = _cbm_match_node(nodes_by_file, ch["from"]["file"], ch["from"]["line"], ch["from"]["end_line"], ch["from"]["name"])
            z_node = _cbm_match_node(nodes_by_file, ch["to"]["file"], ch["to"]["line"], ch["to"]["end_line"], ch["to"]["name"])
            if a_node is None or z_node is None:
                continue
            resolved_chains += 1
            depth = min(8, ch["hops"] + 1)
            payload, _, ms, is_err = client.call_tool(
                "trace_path",
                {
                    "project": project,
                    "function_name": a_node["qn"],
                    "direction": "outbound",
                    "depth": depth,
                    "limit": 500,
                    "include_tests": True,
                    "format": "json",
                },
                timeout=60.0,
            )
            path_times.append(ms)
            slow_queries.append({"op": "trace_outbound", "idx": idx, "query": a_node["qn"], "ms": round(ms, 2)})
            if not is_err and isinstance(payload, dict):
                callees_obj = payload.get("callees") or {}
                found = False
                for grp in callees_obj.get("groups", []):
                    prefix = grp.get("qn_prefix", "")
                    for row in grp.get("rows", []):
                        cname = row[0]
                        cqn = f"{prefix}.{cname}" if prefix else cname
                        if cqn == z_node["qn"]:
                            found = True
                            break
                        cn = nodes_by_qn.get(cqn)
                        if cn and decl_matches(
                            cn["file"], cn["start_line"], cn["end_line"],
                            ch["to"]["file"], ch["to"]["line"], ch["to"]["end_line"],
                        ):
                            found = True
                            break
                    if found:
                        break
                if found:
                    path_hits += 1
    finally:
        client.close()

    all_times = caller_times + path_times
    slow_queries.sort(key=lambda x: x["ms"], reverse=True)

    return {
        "index_seconds": index_s,
        "edge_strategies": dict(strat_counts),
        "targets_resolved": resolved_targets,
        "targets_total": len(targets),
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "multi_hop": {
            "total_chains": len(chains),
            "chains_endpoints_resolved": resolved_chains,
            "recovered": path_hits,
            "accuracy": round(path_hits / len(chains), 4) if chains else 0.0,
        },
        "latency": {
            "callers_all": latency_stats(caller_times),
            "trace_outbound": latency_stats(path_times),
            "combined_all": latency_stats(all_times),
            "top_5_slowest": slow_queries[:5],
        },
    }


# ---------------------------------------------------------------------------
# Competitor 3: repowise 0.66.0 (AST + tsconfig call graph)
# ---------------------------------------------------------------------------


def eval_repowise_typed(
    repo_key: str,
    repo: Path,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
    chains: list[dict[str, Any]],
) -> dict[str, Any]:
    from repowise.core.ingestion import ASTParser, FileTraverser, GraphBuilder, wire_tsconfig_resolver

    t0 = time.perf_counter()
    builder = GraphBuilder(repo)
    parser = ASTParser()
    for info in FileTraverser(repo).traverse():
        try:
            builder.add_file(parser.parse_file(info, Path(info.abs_path).read_bytes()))
        except Exception:
            continue
    try:
        wire_tsconfig_resolver(builder, repo)
    except Exception:
        pass
    graph = builder.build()
    index_s = round(time.perf_counter() - t0, 3)

    # Index nodes & call edges
    nodes_by_file: dict[str, list[dict[str, Any]]] = defaultdict(list)
    node_info: dict[Any, dict[str, Any]] = {}
    for nid, data in graph.nodes(data=True):
        fpath = data.get("file_path")
        if not fpath:
            continue
        rel = norm_rel(fpath, repo)
        info = {
            "id": nid,
            "name": data.get("name") or "",
            "file": rel,
            "start_line": int(data.get("start_line") or 0),
            "end_line": int(data.get("end_line") or data.get("start_line") or 0),
            "node_type": data.get("node_type") or "",
        }
        node_info[nid] = info
        if info["node_type"] == "symbol":
            nodes_by_file[rel].append(info)

    call_out: dict[Any, list[tuple[Any, list[int]]]] = defaultdict(list)
    call_in: dict[Any, list[tuple[Any, list[int]]]] = defaultdict(list)
    for u, v, data in graph.edges(data=True):
        if data.get("edge_type") != "calls":
            continue
        if u not in node_info or v not in node_info:
            continue
        lines = data.get("call_lines") or ([data["call_line"]] if data.get("call_line") else [])
        call_out[u].append((v, [int(x) for x in lines if x]))
        call_in[v].append((u, [int(x) for x in lines if x]))

    def match_nodes(file_rel: str, line: int, end_line: int, name: str) -> list[Any]:
        cands = nodes_by_file.get(file_rel, [])
        hits = [n["id"] for n in cands if n["name"] == name and decl_matches(file_rel, n["start_line"], n["end_line"], file_rel, line, end_line)]
        if hits:
            return hits
        same_name = [n for n in cands if n["name"] == name]
        if same_name:
            best = min(same_name, key=lambda n: abs(n["start_line"] - line))
            if abs(best["start_line"] - line) <= 15:
                return [best["id"]]
        return []

    caller_times: list[float] = []
    path_times: list[float] = []
    totals = Counter()
    resolved_targets = 0

    for tgt in targets:
        q0 = time.perf_counter()
        tids = match_nodes(tgt["file"], tgt["line"], tgt["end_line"], tgt["name"])
        pred_callers: set[tuple[str, int]] = set()
        pred_sites: set[tuple[str, int]] = set()
        if tids:
            resolved_targets += 1
            for tid in tids:
                for src_id, lines in call_in.get(tid, []):
                    sn = node_info[src_id]
                    pred_callers.add((sn["file"], sn["start_line"]))
                    for l in lines:
                        pred_sites.add((sn["file"], l))
        caller_times.append((time.perf_counter() - q0) * 1000.0)
        g = grade_target_callers(oracle, tgt, pred_callers, pred_sites if pred_sites else None)
        totals.update(g)

    path_hits = 0
    resolved_chains = 0
    for ch in chains:
        q0 = time.perf_counter()
        a_ids = match_nodes(ch["from"]["file"], ch["from"]["line"], ch["from"]["end_line"], ch["from"]["name"])
        z_ids = set(match_nodes(ch["to"]["file"], ch["to"]["line"], ch["to"]["end_line"], ch["to"]["name"]))
        found = False
        if a_ids and z_ids:
            resolved_chains += 1
            max_d = ch["hops"] + 1
            q = deque([(aid, 0) for aid in a_ids])
            seen = set(a_ids)
            while q and not found:
                curr, d = q.popleft()
                if d >= max_d:
                    continue
                for nxt, _ in call_out.get(curr, []):
                    if nxt in z_ids:
                        found = True
                        break
                    if nxt not in seen:
                        seen.add(nxt)
                        q.append((nxt, d + 1))
        path_times.append((time.perf_counter() - q0) * 1000.0)
        if found:
            path_hits += 1

    return {
        "index_seconds": index_s,
        "graph_nodes": graph.number_of_nodes(),
        "graph_edges": graph.number_of_edges(),
        "targets_resolved": resolved_targets,
        "targets_total": len(targets),
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "caller_site": prf1(totals["site_pred_tp"], totals["site_pred_judged"], totals["site_gt_hit"], totals["site_gt"]) if totals["site_gt"] else None,
        "multi_hop": {
            "total_chains": len(chains),
            "chains_endpoints_resolved": resolved_chains,
            "recovered": path_hits,
            "accuracy": round(path_hits / len(chains), 4) if chains else 0.0,
        },
        "latency": {
            "callers_all": latency_stats(caller_times),
            "path_bfs": latency_stats(path_times),
            "combined_all": latency_stats(caller_times + path_times),
        },
    }


# ---------------------------------------------------------------------------
# Competitor 4: graphifyy 0.9.137 (code-only AST graph)
# ---------------------------------------------------------------------------


def _parse_graphify_line(loc: Any) -> int:
    if not loc:
        return 0
    m = re.search(r"L(\d+)", str(loc))
    return int(m.group(1)) if m else 0


def _clean_graphify_name(label: str) -> str:
    s = (label or "").strip()
    if s.endswith("()"):
        s = s[:-2]
    if "." in s:
        s = s.split(".")[-1]
    return s


def eval_graphify_typed(
    repo_key: str,
    repo: Path,
    lang: str,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
    chains: list[dict[str, Any]],
) -> dict[str, Any]:
    from graphify import extract as g_extract

    exts = {"typescript": (".ts", ".tsx", ".js", ".jsx"), "python": (".py",), "rust": (".rs",)}[lang]
    # Collect all tracked source files of this language in the repo (full repo scale)
    ls = subprocess.run(["git", "-C", str(repo), "ls-files"], capture_output=True, text=True, check=True)
    src_files = [
        repo / f
        for f in ls.stdout.splitlines()
        if f and any(f.endswith(e) for e in exts) and not f.endswith(".d.ts") and (repo / f).is_file()
    ]

    gf_cache = STATE_ROOT / "graphify_cache" / repo_key
    shutil.rmtree(gf_cache, ignore_errors=True)
    gf_cache.mkdir(parents=True, exist_ok=True)
    t0 = time.perf_counter()
    ext = g_extract.extract(src_files, cache_root=gf_cache, root=repo, parallel=True)
    index_s = round(time.perf_counter() - t0, 3)

    nodes_by_id: dict[str, dict[str, Any]] = {}
    nodes_by_file: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for n in ext.get("nodes", []):
        sf = norm_rel(n.get("source_file", ""), repo)
        line = _parse_graphify_line(n.get("source_location"))
        nm = _clean_graphify_name(n.get("label", ""))
        info = {"id": n["id"], "name": nm, "file": sf, "line": line, "callable": bool(n.get("_callable"))}
        nodes_by_id[n["id"]] = info
        if sf:
            nodes_by_file[sf].append(info)

    call_out: dict[str, list[tuple[str, int]]] = defaultdict(list)
    call_in: dict[str, list[tuple[str, int]]] = defaultdict(list)
    for e in ext.get("edges", []):
        if e.get("relation") not in ("calls", "indirect_call"):
            continue
        u, v = e.get("source"), e.get("target")
        if u not in nodes_by_id or v not in nodes_by_id:
            continue
        eline = _parse_graphify_line(e.get("source_location"))
        call_out[u].append((v, eline))
        call_in[v].append((u, eline))

    def match_nodes(file_rel: str, line: int, end_line: int, name: str) -> list[str]:
        cands = nodes_by_file.get(file_rel, [])
        exact = [n["id"] for n in cands if n["name"] == name and line - 5 <= n["line"] <= max(line, end_line) + 2]
        if exact:
            return exact
        same_name = [n for n in cands if n["name"] == name]
        if same_name:
            best = min(same_name, key=lambda n: abs(n["line"] - line))
            if abs(best["line"] - line) <= 15:
                return [best["id"]]
        return []

    caller_times: list[float] = []
    path_times: list[float] = []
    totals = Counter()
    resolved_targets = 0

    for tgt in targets:
        q0 = time.perf_counter()
        tids = match_nodes(tgt["file"], tgt["line"], tgt["end_line"], tgt["name"])
        pred_callers: set[tuple[str, int]] = set()
        pred_sites: set[tuple[str, int]] = set()
        if tids:
            resolved_targets += 1
            for tid in tids:
                for src_id, eline in call_in.get(tid, []):
                    sn = nodes_by_id[src_id]
                    pred_callers.add((sn["file"], sn["line"]))
                    if eline > 0:
                        pred_sites.add((sn["file"], eline))
        caller_times.append((time.perf_counter() - q0) * 1000.0)
        g = grade_target_callers(oracle, tgt, pred_callers, pred_sites if pred_sites else None)
        totals.update(g)

    path_hits = 0
    resolved_chains = 0
    for ch in chains:
        q0 = time.perf_counter()
        a_ids = match_nodes(ch["from"]["file"], ch["from"]["line"], ch["from"]["end_line"], ch["from"]["name"])
        z_ids = set(match_nodes(ch["to"]["file"], ch["to"]["line"], ch["to"]["end_line"], ch["to"]["name"]))
        found = False
        if a_ids and z_ids:
            resolved_chains += 1
            max_d = ch["hops"] + 1
            q = deque([(aid, 0) for aid in a_ids])
            seen = set(a_ids)
            while q and not found:
                curr, d = q.popleft()
                if d >= max_d:
                    continue
                for nxt, _ in call_out.get(curr, []):
                    if nxt in z_ids:
                        found = True
                        break
                    if nxt not in seen:
                        seen.add(nxt)
                        q.append((nxt, d + 1))
        path_times.append((time.perf_counter() - q0) * 1000.0)
        if found:
            path_hits += 1

    return {
        "index_seconds": index_s,
        "files_extracted": len(src_files),
        "graph_nodes": len(nodes_by_id),
        "graph_call_edges": sum(len(v) for v in call_out.values()),
        "targets_resolved": resolved_targets,
        "targets_total": len(targets),
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "caller_site": prf1(totals["site_pred_tp"], totals["site_pred_judged"], totals["site_gt_hit"], totals["site_gt"]) if totals["site_gt"] else None,
        "multi_hop": {
            "total_chains": len(chains),
            "chains_endpoints_resolved": resolved_chains,
            "recovered": path_hits,
            "accuracy": round(path_hits / len(chains), 4) if chains else 0.0,
        },
        "latency": {
            "callers_all": latency_stats(caller_times),
            "path_bfs": latency_stats(path_times),
            "combined_all": latency_stats(caller_times + path_times),
        },
    }


# ---------------------------------------------------------------------------
# Competitor 5: ripgrep -w naive word-match baseline
# ---------------------------------------------------------------------------


def eval_ripgrep_typed(
    repo: Path,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
) -> dict[str, Any]:
    caller_times: list[float] = []
    totals = Counter()

    for tgt in targets:
        q0 = time.perf_counter()
        proc = subprocess.run(
            [str(RG_EXE), "--json", "-w", "--fixed-strings", tgt["name"], str(repo)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
        )
        ms = (time.perf_counter() - q0) * 1000.0
        caller_times.append(ms)

        pred_callers: set[tuple[str, int]] = set()
        pred_sites: set[tuple[str, int]] = set()
        for line in proc.stdout.splitlines():
            try:
                obj = json.loads(line)
            except Exception:
                continue
            if obj.get("type") != "match":
                continue
            d = obj["data"]
            rel = norm_rel(d["path"]["text"], repo)
            if rel not in oracle.scope_files:
                continue
            lno = int(d["line_number"])
            # Exclude the target's own declaration line
            if rel == tgt["file"] and abs(lno - tgt["line"]) <= 1:
                continue
            pred_sites.add((rel, lno))
            pred_callers.add(oracle.enclosing_decl(rel, lno))

        g = grade_target_callers(oracle, tgt, pred_callers, pred_sites)
        totals.update(g)

    return {
        "index_seconds": 0.0,
        "targets_total": len(targets),
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "caller_site": prf1(totals["site_pred_tp"], totals["site_pred_judged"], totals["site_gt_hit"], totals["site_gt"]),
        "multi_hop": {"supported": False, "accuracy": 0.0},
        "latency": {"callers_all": latency_stats(caller_times), "combined_all": latency_stats(caller_times)},
    }


# ---------------------------------------------------------------------------
# Competitor 6: ast-grep (sg) structural call-pattern baseline
# ---------------------------------------------------------------------------


def eval_ast_grep_typed(
    repo: Path,
    lang: str,
    oracle: OracleGraph,
    targets: list[dict[str, Any]],
) -> dict[str, Any]:
    caller_times: list[float] = []
    totals = Counter()
    sg_lang = {"typescript": "typescript", "python": "python", "rust": "rust"}[lang]

    for tgt in targets:
        nm = tgt["name"]
        patterns = [f"{nm}($$$)", f"$OBJ.{nm}($$$)"]
        if lang == "typescript":
            patterns.append(f"new {nm}($$$)")
        elif lang == "rust":
            patterns.append(f"$MOD::{nm}($$$)")

        q0 = time.perf_counter()
        pred_callers: set[tuple[str, int]] = set()
        pred_sites: set[tuple[str, int]] = set()
        for pat in patterns:
            proc = subprocess.run(
                ["sg", "run", "--lang", sg_lang, "--pattern", pat, "--json=compact", str(repo)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=30,
            )
            if proc.stdout.strip():
                try:
                    matches = json.loads(proc.stdout)
                except Exception:
                    matches = []
                for m in matches:
                    rel = norm_rel(m["file"], repo)
                    if rel not in oracle.scope_files:
                        continue
                    lno = int(m["range"]["start"]["line"]) + 1
                    end_lno = int(m["range"]["end"]["line"]) + 1
                    if rel == tgt["file"] and abs(lno - tgt["line"]) <= 1:
                        continue
                    pred_sites.add((rel, lno))
                    pred_callers.add(oracle.enclosing_decl(rel, lno))
        ms = (time.perf_counter() - q0) * 1000.0
        caller_times.append(ms)

        g = grade_target_callers(oracle, tgt, pred_callers, pred_sites)
        totals.update(g)

    return {
        "index_seconds": 0.0,
        "targets_total": len(targets),
        "caller_edge": prf1(totals["edge_pred_tp"], totals["edge_pred_judged"], totals["edge_gt_hit"], totals["edge_gt"]),
        "caller_site": prf1(totals["site_pred_tp"], totals["site_pred_judged"], totals["site_gt_hit"], totals["site_gt"]),
        "multi_hop": {"supported": False, "accuracy": 0.0},
        "latency": {"callers_all": latency_stats(caller_times), "combined_all": latency_stats(caller_times)},
    }


# ---------------------------------------------------------------------------
# Honest Non-Typed Rust Evaluation on BurntSushi/ripgrep
# ---------------------------------------------------------------------------


def build_rust_ast_truth(repo: Path, scope_files: list[str]) -> dict[str, Any]:
    """Build exact tree-sitter-rust AST ground truth for BurntSushi/ripgrep.

    Extracts all `function_item` declarations (with enclosing `impl` type if any) and
    all `call_expression` sites. Separates:
      1. Uniquely-named functions/methods (15 targets): name occurs in exactly one `fn`
         across `crates/`, so every syntax call expression of that name is an unambiguous true call.
      2. Overloaded / multi-definition methods (10 targets): same method name defined on
         multiple structs/traits, with exact `self.method()` (same impl type) & `Type::method()`
         calls verified from AST, plus full reporting of cross-type ambiguity traps!
    """
    import tree_sitter
    import tree_sitter_rust

    lang = tree_sitter.Language(tree_sitter_rust.language())
    parser = tree_sitter.Parser(lang)

    decls: list[dict[str, Any]] = []
    decls_by_file: dict[str, list[dict[str, Any]]] = defaultdict(list)
    calls: list[dict[str, Any]] = []

    def text_of(src: bytes, node) -> str:
        return src[node.start_byte: node.end_byte].decode("utf-8", "replace")

    for rel in scope_files:
        src = (repo / rel).read_bytes()
        tree = parser.parse(src)

        def walk(node, impl_type: str | None, fn_stack: list[dict[str, Any]], in_cfg_test: bool) -> None:
            # Skip #[cfg(test)] mod tests blocks
            if node.type == "mod_item":
                prev = node.prev_named_sibling
                if prev is not None and prev.type == "attribute_item" and "test" in text_of(src, prev):
                    return
                if in_cfg_test:
                    return

            if node.type == "impl_item":
                ty_node = node.child_by_field_name("type")
                ty_name = None
                if ty_node is not None:
                    raw_t = text_of(src, ty_node)
                    # Strip generics & paths: e.g. Foo<'a, T> -> Foo
                    m = re.search(r"([A-Za-z_][A-Za-z0-9_]*)\s*(?:<|$)", raw_t.split("::")[-1])
                    ty_name = m.group(1) if m else raw_t
                for ch in node.children:
                    walk(ch, ty_name, fn_stack, in_cfg_test)
                return

            if node.type == "function_item":
                name_node = node.child_by_field_name("name")
                if name_node is not None:
                    nm = text_of(src, name_node)
                    d = {
                        "file": rel,
                        "line": name_node.start_point[0] + 1,
                        "start_line": node.start_point[0] + 1,
                        "end_line": node.end_point[0] + 1,
                        "name": nm,
                        "impl_type": impl_type,
                        "kind": "method" if impl_type else "function",
                    }
                    decls.append(d)
                    decls_by_file[rel].append(d)
                    for ch in node.children:
                        walk(ch, impl_type, [d, *fn_stack], in_cfg_test)
                    return

            if node.type == "call_expression":
                fn_node = node.child_by_field_name("function")
                if fn_node is not None:
                    call_line = fn_node.end_point[0] + 1
                    cname = None
                    ckind = None
                    qualifier = None
                    if fn_node.type == "identifier":
                        cname = text_of(src, fn_node)
                        ckind = "free"
                    elif fn_node.type == "field_expression":
                        fld = fn_node.child_by_field_name("field")
                        val = fn_node.child_by_field_name("value")
                        if fld is not None:
                            cname = text_of(src, fld)
                            ckind = "method"
                            qualifier = text_of(src, val) if val is not None else None
                    elif fn_node.type == "scoped_identifier":
                        nm_n = fn_node.child_by_field_name("name")
                        path_n = fn_node.child_by_field_name("path")
                        if nm_n is not None:
                            cname = text_of(src, nm_n)
                            ckind = "scoped"
                            qualifier = text_of(src, path_n) if path_n is not None else None
                    elif fn_node.type == "generic_function":
                        inner = fn_node.child_by_field_name("function")
                        if inner is not None:
                            if inner.type == "identifier":
                                cname = text_of(src, inner)
                                ckind = "free"
                            elif inner.type == "field_expression":
                                fld = inner.child_by_field_name("field")
                                val = inner.child_by_field_name("value")
                                if fld is not None:
                                    cname = text_of(src, fld)
                                    ckind = "method"
                                    qualifier = text_of(src, val) if val is not None else None
                            elif inner.type == "scoped_identifier":
                                nm_n = inner.child_by_field_name("name")
                                path_n = inner.child_by_field_name("path")
                                if nm_n is not None:
                                    cname = text_of(src, nm_n)
                                    ckind = "scoped"
                                    qualifier = text_of(src, path_n) if path_n is not None else None
                    if cname:
                        enc = fn_stack[0] if fn_stack else None
                        calls.append(
                            {
                                "caller_file": rel,
                                "call_line": call_line,
                                "caller_fn_line": enc["line"] if enc else 0,
                                "caller_fn_start": enc["start_line"] if enc else 0,
                                "caller_fn_end": enc["end_line"] if enc else 0,
                                "caller_fn_name": enc["name"] if enc else "<module>",
                                "caller_impl_type": impl_type,
                                "callee_name": cname,
                                "call_kind": ckind,
                                "qualifier": qualifier,
                            }
                        )

            for ch in node.children:
                walk(ch, impl_type, fn_stack, in_cfg_test)

        walk(tree.root_node, None, [], False)

    name_counts = Counter(d["name"] for d in decls)
    calls_by_name: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for c in calls:
        calls_by_name[c["callee_name"]].append(c)

    # 1. Sample 15 uniquely-named targets (name_counts == 1, >= 1 real call site)
    rng = random.Random(SEED + 777)
    unique_cands = []
    for d in decls:
        if name_counts[d["name"]] != 1 or len(d["name"]) < 4:
            continue
        cs = [c for c in calls_by_name[d["name"]] if not (c["caller_file"] == d["file"] and c["caller_fn_line"] == d["line"])]
        if not cs:
            continue
        unique_cands.append({**d, "bucket": "unique", "gt_calls": cs})
    unique_cands.sort(key=lambda x: (any(c["caller_file"] != x["file"] for c in x["gt_calls"]), len(x["gt_calls"])), reverse=True)
    # Mix cross-file and local uniquely-named functions deterministically
    rng.shuffle(unique_cands)
    unique_cands.sort(key=lambda x: any(c["caller_file"] != x["file"] for c in x["gt_calls"]), reverse=True)
    picked_unique = unique_cands[:RUST_UNIQUE_TARGETS]

    # 2. Sample 10 overloaded targets (name_counts >= 3) that have provable same-type `self.m()` or `Type::m()` calls
    #    AND competing same-name calls on OTHER types (the exact precision trap without a typed Rust binder!)
    overloaded_cands = []
    for d in decls:
        if name_counts[d["name"]] < 3 or not d["impl_type"] or d["name"] in ("fmt", "default", "clone", "drop"):
            continue
        all_name_calls = calls_by_name[d["name"]]
        same_type_calls = []
        other_type_provable = []
        for c in all_name_calls:
            if c["caller_file"] == d["file"] and c["caller_fn_line"] == d["line"]:
                continue
            q = (c["qualifier"] or "").strip()
            q_tail = q.split("::")[-1] if q else ""
            if c["call_kind"] == "method" and q == "self" and c["caller_impl_type"] == d["impl_type"]:
                same_type_calls.append(c)
            elif c["call_kind"] == "scoped" and (q_tail == d["impl_type"] or (q == "Self" and c["caller_impl_type"] == d["impl_type"])):
                same_type_calls.append(c)
            elif c["call_kind"] == "method" and q == "self" and c["caller_impl_type"] and c["caller_impl_type"] != d["impl_type"]:
                other_type_provable.append(c)
            elif c["call_kind"] == "scoped" and q_tail and q_tail != d["impl_type"] and q_tail != "Self" and q_tail[0:1].isupper():
                other_type_provable.append(c)
        if len(same_type_calls) >= 1 and len(other_type_provable) >= 2:
            overloaded_cands.append(
                {
                    **d,
                    "bucket": "overloaded_method",
                    "name_definitions_in_repo": name_counts[d["name"]],
                    "gt_calls": same_type_calls,
                    "provably_other_type_calls": other_type_provable,
                }
            )
    rng.shuffle(overloaded_cands)
    # Deduplicate by name so we test 10 distinct overloaded method names if possible
    picked_overloaded = []
    seen_names: set[str] = set()
    for c in overloaded_cands:
        if c["name"] not in seen_names:
            picked_overloaded.append(c)
            seen_names.add(c["name"])
        if len(picked_overloaded) >= RUST_OVERLOADED_TARGETS:
            break
    if len(picked_overloaded) < RUST_OVERLOADED_TARGETS:
        for c in overloaded_cands:
            if c not in picked_overloaded:
                picked_overloaded.append(c)
            if len(picked_overloaded) >= RUST_OVERLOADED_TARGETS:
                break

    def enclosing_rust_fn(rel: str, line: int) -> tuple[str, int]:
        best = None
        best_span = 10**9
        for d in decls_by_file.get(rel, []):
            if d["start_line"] <= line <= d["end_line"]:
                span = d["end_line"] - d["start_line"]
                if span < best_span:
                    best = d
                    best_span = span
        return (rel, best["line"]) if best else (rel, 0)

    return {
        "total_rust_decls": len(decls),
        "total_rust_calls": len(calls),
        "unique_targets": picked_unique,
        "overloaded_targets": picked_overloaded,
        "enclosing_fn": enclosing_rust_fn,
    }


def eval_rust_ripgrep(repo: Path, scope_files: list[str]) -> dict[str, Any]:
    print("\n=== Honest Rust Evaluation: BurntSushi/ripgrep ===", flush=True)
    scope_set = set(scope_files)
    truth = build_rust_ast_truth(repo, scope_files)
    unique_tgts = truth["unique_targets"]
    over_tgts = truth["overloaded_targets"]
    all_tgts = unique_tgts + over_tgts
    enc_fn = truth["enclosing_fn"]
    print(
        f"  Rust AST truth: {truth['total_rust_decls']} fns, {truth['total_rust_calls']} calls; "
        f"sampled {len(unique_tgts)} unique + {len(over_tgts)} overloaded targets",
        flush=True,
    )

    def grade_rust_preds(tool_preds: dict[int, set[tuple[str, int]]]) -> dict[str, Any]:
        # Unique bucket: exact P/R/F1 against all AST calls
        u_gt, u_gt_hit, u_pred, u_tp = 0, 0, 0, 0
        for i, tgt in enumerate(unique_tgts):
            gt_callers = {(c["caller_file"], c["caller_fn_line"]) for c in tgt["gt_calls"]}
            preds = {(f, l) for (f, l) in tool_preds.get(i, set()) if f in scope_set}
            u_gt += len(gt_callers)
            u_pred += len(preds)
            for cf, cl in gt_callers:
                if any(pf == cf and abs(pl - cl) <= 5 for pf, pl in preds):
                    u_gt_hit += 1
            for pf, pl in preds:
                if any(pf == cf and abs(pl - cl) <= 5 for cf, cl in gt_callers):
                    u_tp += 1

        # Overloaded bucket:
        #   - Recall on provable same-type calls (`self.m()` / `Type::m()`)
        #   - Wrong-type false positive rate: how many predicted callers are PROVABLY calling a DIFFERENT struct's method!
        o_gt, o_gt_hit, o_pred, o_wrong_type = 0, 0, 0, 0
        for j, tgt in enumerate(over_tgts):
            idx = len(unique_tgts) + j
            gt_callers = {(c["caller_file"], c["caller_fn_line"]) for c in tgt["gt_calls"]}
            wrong_callers = {(c["caller_file"], c["caller_fn_line"]) for c in tgt["provably_other_type_calls"]}
            preds = {(f, l) for (f, l) in tool_preds.get(idx, set()) if f in scope_set}
            o_gt += len(gt_callers)
            o_pred += len(preds)
            for cf, cl in gt_callers:
                if any(pf == cf and abs(pl - cl) <= 5 for pf, pl in preds):
                    o_gt_hit += 1
            for pf, pl in preds:
                if any(pf == wf and abs(pl - wl) <= 5 for wf, wl in wrong_callers) and not any(
                    pf == cf and abs(pl - cl) <= 5 for cf, cl in gt_callers
                ):
                    o_wrong_type += 1

        return {
            "unique_15_targets": prf1(u_tp, u_pred, u_gt_hit, u_gt),
            "overloaded_10_targets": {
                "same_type_gt": o_gt,
                "same_type_recalled": o_gt_hit,
                "same_type_recall": round(o_gt_hit / o_gt, 4) if o_gt else 0.0,
                "total_predicted_callers": o_pred,
                "provably_wrong_type_callers": o_wrong_type,
                "provably_wrong_type_rate": round(o_wrong_type / o_pred, 4) if o_pred else 0.0,
            },
        }

    results: dict[str, Any] = {
        "repo": "BurntSushi/ripgrep",
        "language": "rust",
        "scope": "crates",
        "ast_summary": {
            "total_decls": truth["total_rust_decls"],
            "total_calls": truth["total_rust_calls"],
            "unique_targets": len(unique_tgts),
            "overloaded_targets": len(over_tgts),
        },
        "tools": {},
    }

    # 1. Codaris v0.3.0: test BOTH codaris_trace (unsupported on Rust!) AND codaris_context (documented fallback)
    c_state = STATE_ROOT / "codaris" / "ripgrep"
    shutil.rmtree(c_state, ignore_errors=True)
    c_state.mkdir(parents=True, exist_ok=True)
    c_env = {**os.environ, "LOCALAPPDATA": str(c_state), "XDG_CACHE_HOME": str(c_state)}
    t0 = time.perf_counter()
    subprocess.run([str(CODARIS_EXE), "index"], cwd=str(repo), env=c_env, check=True, capture_output=True, timeout=180)
    c_idx_s = round(time.perf_counter() - t0, 3)

    c_client = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo, env=c_env, proto="2025-11-25")
    try:
        # 1a. codaris_trace
        trace_times, trace_preds, trace_notes = [], {}, Counter()
        for i, tgt in enumerate(all_tgts):
            p, _, ms, _ = c_client.call_tool(
                "codaris_trace",
                {"symbol": f"{tgt['file']}:{tgt['line']}", "relationship": "callers", "limit": 5000, "format": "json"},
            )
            trace_times.append(ms)
            preds: set[tuple[str, int]] = set()
            if isinstance(p, dict):
                for n in p.get("notes", []):
                    trace_notes[n[:90]] += 1
                for r in p.get("rows", []):
                    frm = r.get("from")
                    if frm and frm.get("path"):
                        preds.add((norm_rel(frm["path"]), int(frm["line"])))
            trace_preds[i] = preds
        results["tools"]["codaris_v030_trace"] = {
            "index_seconds": c_idx_s,
            "supported": False,
            "notes_sample": list(trace_notes.keys())[:2],
            **grade_rust_preds(trace_preds),
            "latency": latency_stats(trace_times),
        }

        # 1b. codaris_context (Codaris's documented lexical/syntax fallback for Rust!)
        ctx_times, ctx_preds, ctx_truncated = [], {}, 0
        for i, tgt in enumerate(all_tgts):
            p, _, ms, _ = c_client.call_tool(
                "codaris_context",
                {"task": f"callers of `{tgt['name']}`", "budget_tokens": 8000, "format": "json"},
            )
            ctx_times.append(ms)
            preds = set()
            if isinstance(p, dict):
                if p.get("truncated"):
                    ctx_truncated += 1
                for ev in p.get("evidence", []):
                    if ev.get("kind") in ("call", "possible call"):
                        rel = norm_rel(ev.get("path", ""))
                        lno = int(ev.get("line", 0))
                        if rel in scope_set:
                            preds.add(enc_fn(rel, lno))
            ctx_preds[i] = preds
        results["tools"]["codaris_v030_context_fallback"] = {
            "index_seconds": c_idx_s,
            "mode": "lexical/syntax fallback (no typed Rust binder)",
            "truncated_queries": ctx_truncated,
            **grade_rust_preds(ctx_preds),
            "latency": latency_stats(ctx_times),
        }
    finally:
        c_client.close()

    # 2. codebase-memory-mcp on Rust
    try:
        cbm_base = STATE_ROOT / "cbm" / "ripgrep"
        shutil.rmtree(cbm_base, ignore_errors=True)
        (cbm_base / "cache").mkdir(parents=True)
        (cbm_base / "runtime").mkdir(parents=True)
        cbm_env = {**os.environ, "CBM_CACHE_DIR": str(cbm_base / "cache"), "CBM_RUNTIME_DIR": str(cbm_base / "runtime")}
        cbm_c = SimpleMcpClient([str(CBM_EXE)], cwd=repo, env=cbm_env, proto="2024-11-05")
        try:
            t0 = time.perf_counter()
            ip, _, _, _ = cbm_c.call_tool("index_repository", {"repo_path": str(repo)}, timeout=300.0)
            cbm_idx_s = round(time.perf_counter() - t0, 3)
            proj = ip["project"]
            db_path = max((p for p in (cbm_base / "cache").rglob("*.db") if p.name not in ("_config.db", "activity.db")), key=lambda p: p.stat().st_size)
            conn = sqlite3.connect(str(db_path))
            nodes_by_qn, nodes_by_file = {}, defaultdict(list)
            for nid, label, name, qn, fpath, sline, eline in conn.execute(
                "SELECT id, label, name, qualified_name, file_path, start_line, end_line FROM nodes"
            ):
                if not fpath:
                    continue
                rel = norm_rel(fpath, repo)
                info = {"label": label, "name": name or "", "qn": qn or "", "file": rel, "start_line": int(sline or 0), "end_line": int(eline or sline or 0)}
                if qn:
                    nodes_by_qn[qn] = info
                if label not in ("File", "Module", "Folder", "Package"):
                    nodes_by_file[rel].append(info)
            conn.close()

            cbm_times, cbm_preds, cbm_res = [], {}, 0
            for i, tgt in enumerate(all_tgts):
                node = _cbm_match_node(nodes_by_file, tgt["file"], tgt["line"], tgt["end_line"], tgt["name"])
                preds = set()
                if node is not None:
                    cbm_res += 1
                    p, _, ms, is_err = cbm_c.call_tool(
                        "trace_path",
                        {"project": proj, "function_name": node["qn"], "direction": "inbound", "depth": 1, "limit": 500, "include_tests": True, "format": "json"},
                    )
                    cbm_times.append(ms)
                    if not is_err and isinstance(p, dict):
                        for grp in (p.get("callers") or {}).get("groups", []):
                            pref = grp.get("qn_prefix", "")
                            for row in grp.get("rows", []):
                                cn = nodes_by_qn.get(f"{pref}.{row[0]}" if pref else row[0])
                                if cn:
                                    preds.add((cn["file"], 0 if cn["label"] in ("File", "Module") else cn["start_line"]))
                cbm_preds[i] = preds
            results["tools"]["codebase_memory_mcp"] = {
                "index_seconds": cbm_idx_s,
                "targets_resolved": cbm_res,
                **grade_rust_preds(cbm_preds),
                "latency": latency_stats(cbm_times),
            }
        finally:
            cbm_c.close()
    except Exception as e:
        results["tools"]["codebase_memory_mcp"] = {"error": str(e)}

    # 3. repowise on Rust
    try:
        from repowise.core.ingestion import ASTParser, FileTraverser, GraphBuilder

        t0 = time.perf_counter()
        builder, parser = GraphBuilder(repo), ASTParser()
        for info in FileTraverser(repo).traverse():
            try:
                builder.add_file(parser.parse_file(info, Path(info.abs_path).read_bytes()))
            except Exception:
                continue
        g = builder.build()
        rw_idx_s = round(time.perf_counter() - t0, 3)
        rw_nodes_by_file, rw_info = defaultdict(list), {}
        for nid, data in g.nodes(data=True):
            if not data.get("file_path"):
                continue
            rel = norm_rel(data["file_path"], repo)
            inf = {"id": nid, "name": data.get("name") or "", "file": rel, "start_line": int(data.get("start_line") or 0), "end_line": int(data.get("end_line") or data.get("start_line") or 0)}
            rw_info[nid] = inf
            if data.get("node_type") == "symbol":
                rw_nodes_by_file[rel].append(inf)
        rw_in = defaultdict(list)
        for u, v, data in g.edges(data=True):
            if data.get("edge_type") == "calls" and u in rw_info and v in rw_info:
                rw_in[v].append(u)
        rw_times, rw_preds, rw_res = [], {}, 0
        for i, tgt in enumerate(all_tgts):
            q0 = time.perf_counter()
            cands = [n["id"] for n in rw_nodes_by_file.get(tgt["file"], []) if n["name"] == tgt["name"] and decl_matches(tgt["file"], n["start_line"], n["end_line"], tgt["file"], tgt["line"], tgt["end_line"])]
            preds = set()
            if cands:
                rw_res += 1
                for tid in cands:
                    for uid in rw_in.get(tid, []):
                        preds.add((rw_info[uid]["file"], rw_info[uid]["start_line"]))
            rw_times.append((time.perf_counter() - q0) * 1000.0)
            rw_preds[i] = preds
        results["tools"]["repowise"] = {
            "index_seconds": rw_idx_s,
            "targets_resolved": rw_res,
            **grade_rust_preds(rw_preds),
            "latency": latency_stats(rw_times),
        }
    except Exception as e:
        results["tools"]["repowise"] = {"error": str(e)}

    # 4. graphify on Rust
    try:
        from graphify import extract as g_extract

        ls = subprocess.run(["git", "-C", str(repo), "ls-files"], capture_output=True, text=True, check=True)
        rs_files = [repo / f for f in ls.stdout.splitlines() if f.endswith(".rs") and (repo / f).is_file()]
        gf_cache = STATE_ROOT / "graphify_cache" / "ripgrep"
        shutil.rmtree(gf_cache, ignore_errors=True)
        gf_cache.mkdir(parents=True, exist_ok=True)
        t0 = time.perf_counter()
        ext = g_extract.extract(rs_files, cache_root=gf_cache, root=repo, parallel=True)
        gf_idx_s = round(time.perf_counter() - t0, 3)
        gn_id, gn_file = {}, defaultdict(list)
        for n in ext.get("nodes", []):
            sf = norm_rel(n.get("source_file", ""), repo)
            inf = {"id": n["id"], "name": _clean_graphify_name(n.get("label", "")), "file": sf, "line": _parse_graphify_line(n.get("source_location"))}
            gn_id[n["id"]] = inf
            if sf:
                gn_file[sf].append(inf)
        gf_in = defaultdict(list)
        for e in ext.get("edges", []):
            if e.get("relation") in ("calls", "indirect_call") and e.get("source") in gn_id and e.get("target") in gn_id:
                gf_in[e["target"]].append(e["source"])
        gf_times, gf_preds, gf_res = [], {}, 0
        for i, tgt in enumerate(all_tgts):
            q0 = time.perf_counter()
            cands = [n["id"] for n in gn_file.get(tgt["file"], []) if n["name"] == tgt["name"] and tgt["line"] - 5 <= n["line"] <= tgt["end_line"] + 2]
            preds = set()
            if cands:
                gf_res += 1
                for tid in cands:
                    for uid in gf_in.get(tid, []):
                        preds.add((gn_id[uid]["file"], gn_id[uid]["line"]))
            gf_times.append((time.perf_counter() - q0) * 1000.0)
            gf_preds[i] = preds
        results["tools"]["graphify"] = {
            "index_seconds": gf_idx_s,
            "targets_resolved": gf_res,
            **grade_rust_preds(gf_preds),
            "latency": latency_stats(gf_times),
        }
    except Exception as e:
        results["tools"]["graphify"] = {"error": str(e)}

    # 5. ast-grep baseline on Rust
    sg_times, sg_preds = [], {}
    for i, tgt in enumerate(all_tgts):
        nm = tgt["name"]
        q0 = time.perf_counter()
        preds = set()
        for pat in (f"{nm}($$$)", f"$OBJ.{nm}($$$)", f"$MOD::{nm}($$$)"):
            proc = subprocess.run(["sg", "run", "--lang", "rust", "--pattern", pat, "--json=compact", str(repo)], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)
            if proc.stdout.strip():
                for m in json.loads(proc.stdout):
                    rel = norm_rel(m["file"], repo)
                    lno = int(m["range"]["start"]["line"]) + 1
                    if rel in scope_set and not (rel == tgt["file"] and abs(lno - tgt["line"]) <= 1):
                        preds.add(enc_fn(rel, lno))
        sg_times.append((time.perf_counter() - q0) * 1000.0)
        sg_preds[i] = preds
    results["tools"]["ast_grep_baseline"] = {
        "index_seconds": 0.0,
        **grade_rust_preds(sg_preds),
        "latency": latency_stats(sg_times),
    }

    # 6. ripgrep -w baseline on Rust
    rg_times, rg_preds = [], {}
    for i, tgt in enumerate(all_tgts):
        q0 = time.perf_counter()
        proc = subprocess.run([str(RG_EXE), "--json", "-w", "--fixed-strings", tgt["name"], str(repo)], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)
        rg_times.append((time.perf_counter() - q0) * 1000.0)
        preds = set()
        for line in proc.stdout.splitlines():
            try:
                obj = json.loads(line)
            except Exception:
                continue
            if obj.get("type") != "match":
                continue
            rel = norm_rel(obj["data"]["path"]["text"], repo)
            lno = int(obj["data"]["line_number"])
            if rel in scope_set and not (rel == tgt["file"] and abs(lno - tgt["line"]) <= 1):
                preds.add(enc_fn(rel, lno))
        rg_preds[i] = preds
    results["tools"]["ripgrep_name_baseline"] = {
        "index_seconds": 0.0,
        **grade_rust_preds(rg_preds),
        "latency": latency_stats(rg_times),
    }

    for tname, tdata in results["tools"].items():
        if "error" in tdata:
            print(f"  {tname:30} ERROR: {tdata['error']}", flush=True)
        else:
            u = tdata["unique_15_targets"]
            o = tdata["overloaded_10_targets"]
            lat = tdata["latency"]
            print(
                f"  {tname:30} unique P={u['precision']:.3f} R={u['recall']:.3f} F1={u['f1']:.3f} | "
                f"overloaded R={o['same_type_recall']:.3f} wrongType={o['provably_wrong_type_rate']:.3f} ({o['provably_wrong_type_callers']}/{o['total_predicted_callers']}) | "
                f"p50={lat['p50_ms']}ms p99={lat['p99_ms']}ms",
                flush=True,
            )
    return results


# ---------------------------------------------------------------------------
# Main Runner & Pooled Aggregation
# ---------------------------------------------------------------------------


def aggregate_pooled(repos_out: dict[str, Any]) -> dict[str, Any]:
    tool_names = [
        "codaris_v030",
        "codebase_memory_mcp",
        "repowise",
        "graphify",
        "ast_grep_baseline",
        "ripgrep_name_baseline",
    ]
    pooled: dict[str, Any] = {}
    for tname in tool_names:
        tp = pred = gt = gt_hit = 0
        chains_total = chains_hit = 0
        fc_count = inv_misses = inv_hit = 0
        p50s, p95s, p99s, maxs, idx_ss = [], [], [], [], []
        repos_ok = 0
        for rkey, rdata in repos_out.items():
            td = rdata["tools"].get(tname)
            if not td or "error" in td:
                continue
            repos_ok += 1
            ce = td["caller_edge"]
            tp += ce["tp_prec"]
            pred += ce["predicted"]
            gt += ce["ground_truth"]
            gt_hit += ce["tp_rec"]
            if "index_seconds" in td:
                idx_ss.append(td["index_seconds"])
            mh = td.get("multi_hop") or {}
            if "total_chains" in mh:
                chains_total += mh["total_chains"]
                if tname == "codaris_v030":
                    chains_hit += mh["trace_path_exact_endpoints"]
                    inv_hit += mh["investigate_exact_endpoints"]
                    fc_count += mh["false_completeness_count"]
                    inv_misses += mh["investigate_misses"]
                else:
                    chains_hit += mh.get("recovered", 0)
            lat = (td.get("latency") or {}).get("combined_all") or {}
            if lat.get("p50_ms") is not None:
                p50s.append(lat["p50_ms"])
                p95s.append(lat["p95_ms"])
                p99s.append(lat["p99_ms"])
                maxs.append(lat["max_ms"])

        p = tp / pred if pred else 0.0
        r = gt_hit / gt if gt else 0.0
        f1 = (2 * p * r / (p + r)) if (p + r) else 0.0
        entry: dict[str, Any] = {
            "repos_completed": repos_ok,
            "total_index_seconds": round(sum(idx_ss), 2),
            "caller_edge_pooled": {
                "tp": tp,
                "predicted": pred,
                "ground_truth": gt,
                "recall_hits": gt_hit,
                "precision": round(p, 4),
                "recall": round(r, 4),
                "f1": round(f1, 4),
            },
            "multi_hop_pooled": {
                "total_chains": chains_total,
                "recovered": chains_hit,
                "accuracy": round(chains_hit / chains_total, 4) if chains_total else None,
            },
            "latency_across_repos_ms": {
                "median_repo_p50_ms": percentile(p50s, 50),
                "max_repo_p95_ms": max(p95s) if p95s else None,
                "max_repo_p99_ms": max(p99s) if p99s else None,
                "worst_single_query_ms": max(maxs) if maxs else None,
            },
        }
        if tname == "codaris_v030" and chains_total:
            entry["multi_hop_pooled"]["investigate_recovered"] = inv_hit
            entry["multi_hop_pooled"]["investigate_accuracy"] = round(inv_hit / chains_total, 4)
            entry["multi_hop_pooled"]["false_completeness_count"] = fc_count
            entry["multi_hop_pooled"]["false_completeness_rate"] = round(fc_count / chains_total, 4)
            entry["multi_hop_pooled"]["false_completeness_among_misses"] = round(fc_count / inv_misses, 4) if inv_misses else 0.0
        pooled[tname] = entry
    return pooled


def main() -> int:
    t_all = time.perf_counter()
    STATE_ROOT.mkdir(parents=True, exist_ok=True)
    oracle_dir = STATE_ROOT / "oracles"
    oracle_dir.mkdir(parents=True, exist_ok=True)
    manifest = json.loads(CORPORA_MANIFEST.read_text(encoding="utf-8-sig"))

    full_out: dict[str, Any] = {
        "benchmark": "independent_semantic_callgraph_multihop_latency",
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "seed": SEED,
        "sample_protocol": {
            "targets_per_typed_repo": SAMPLE_TARGETS,
            "chains_per_typed_repo": SAMPLE_CHAINS,
            "rust_unique_targets": RUST_UNIQUE_TARGETS,
            "rust_overloaded_targets": RUST_OVERLOADED_TARGETS,
        },
        "tool_versions": {
            "codaris_v030": subprocess.run([str(CODARIS_EXE), "--version"], capture_output=True, text=True).stdout.strip(),
            "codebase_memory_mcp": subprocess.run([str(CBM_EXE), "--version"], capture_output=True, text=True).stdout.strip(),
            "ripgrep": subprocess.run([str(RG_EXE), "--version"], capture_output=True, text=True).stdout.splitlines()[0].strip(),
            "ast_grep": subprocess.run(["sg", "--version"], capture_output=True, text=True).stdout.strip(),
        },
        "typed_repos": {},
        "pooled_typed": {},
        "rust_evaluation": {},
    }

    for spec in REPO_SPECS:
        rkey = spec["key"]
        lang = spec["lang"]
        scope = spec["scope"]
        m = manifest[rkey]
        repo = Path(m["path"])
        print(f"\n=== [{rkey}] ({m['repo']} @ {m['sha'][:8]}, {lang}, scope={scope}, tracked={m['tracked_files']}) ===", flush=True)

        scope_files = list_scope_files(repo, scope, lang)
        oracle_path = oracle_dir / f"{rkey}.oracle.json"
        if lang == "typescript":
            raw_oracle = run_ts_oracle(repo, scope_files, oracle_path)
        else:
            raw_oracle = run_pyright_oracle(repo, scope_files, oracle_path)

        oracle = OracleGraph(raw_oracle, set(scope_files))
        repo_seed = SEED + (zlib.crc32(rkey.encode("utf-8")) % 10000)
        targets = oracle.sample_targets(SAMPLE_TARGETS, repo_seed)
        chains = oracle.sample_chains(SAMPLE_CHAINS, repo_seed)
        print(
            f"  Oracle graph: {len(oracle.decls)} decls, {sum(len(v) for v in oracle.target_sites.values())} internal calls; "
            f"sampled {len(targets)} targets, {len(chains)} chains (hops={Counter(c['hops'] for c in chains)})",
            flush=True,
        )

        repo_res: dict[str, Any] = {
            "repo": m["repo"],
            "sha": m["sha"],
            "language": lang,
            "tracked_files": m["tracked_files"],
            "oracle_scope": scope,
            "oracle_files_count": len(scope_files),
            "oracle_compiler": raw_oracle.get("compiler"),
            "sampled_targets_count": len(targets),
            "sampled_chains_count": len(chains),
            "sampled_chains_hops": dict(Counter(c["hops"] for c in chains)),
            "tools": {},
        }

        competitors = [
            ("codaris_v030", lambda: eval_codaris_typed(rkey, repo, oracle, targets, chains)),
            ("codebase_memory_mcp", lambda: eval_cbm_typed(rkey, repo, oracle, targets, chains)),
            ("repowise", lambda: eval_repowise_typed(rkey, repo, oracle, targets, chains)),
            ("graphify", lambda: eval_graphify_typed(rkey, repo, lang, oracle, targets, chains)),
            ("ast_grep_baseline", lambda: eval_ast_grep_typed(repo, lang, oracle, targets)),
            ("ripgrep_name_baseline", lambda: eval_ripgrep_typed(repo, oracle, targets)),
        ]

        for tname, fn in competitors:
            try:
                td = fn()
            except Exception as e:
                td = {"error": f"{type(e).__name__}: {e}"}
            repo_res["tools"][tname] = td
            if "error" in td:
                print(f"  {tname:24} ERROR: {td['error']}", flush=True)
            else:
                ce = td["caller_edge"]
                mh = td.get("multi_hop", {})
                mh_acc = mh.get("trace_path_accuracy") if tname == "codaris_v030" else mh.get("accuracy")
                lat = td["latency"]["combined_all"]
                extra = ""
                if tname == "codaris_v030":
                    extra = f" | inv={mh['investigate_accuracy']:.3f} falseComp={mh['false_completeness_rate']:.3f} ({mh['false_completeness_count']}/{mh['total_chains']})"
                print(
                    f"  {tname:24} idx={td.get('index_seconds',0):5.1f}s | "
                    f"P={ce['precision']:.3f} R={ce['recall']:.3f} F1={ce['f1']:.3f} | "
                    f"hop={mh_acc if mh_acc is not None else 'N/A':>5} | "
                    f"p50={lat['p50_ms']}ms p95={lat['p95_ms']}ms p99={lat['p99_ms']}ms max={lat['max_ms']}ms{extra}",
                    flush=True,
                )

        full_out["typed_repos"][rkey] = repo_res

    full_out["pooled_typed"] = aggregate_pooled(full_out["typed_repos"])

    # Honest Rust evaluation on ripgrep
    rg_m = manifest[RUST_SPEC["key"]]
    rg_repo = Path(rg_m["path"])
    rg_files = list_scope_files(rg_repo, RUST_SPEC["scope"], "rust")
    full_out["rust_evaluation"] = eval_rust_ripgrep(rg_repo, rg_files)
    full_out["total_wall_seconds"] = round(time.perf_counter() - t_all, 2)

    OUT_JSON.parent.mkdir(parents=True, exist_ok=True)
    OUT_JSON.write_text(json.dumps(full_out, indent=2) + "\n", encoding="utf-8")
    print(f"\nSaved raw results to {OUT_JSON} (total {full_out['total_wall_seconds']}s)", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
