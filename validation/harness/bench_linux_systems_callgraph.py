#!/usr/bin/env python3
"""Independent Rust + Go call-graph benchmark (callers, callees, call paths).

Ground truth: every identifier in call position is resolved with
textDocument/definition by rust-analyzer (Rust) or gopls (Go). No tool under
test contributes to it. See `judge_callers` for what counts as an error.

  truth    build + cache truth and the seeded questions       (once)
  rivals   index and query every rival, cache their answers   (once)
  codaris  query one codaris build over warm MCP stdio        (per build)
  score    grade cached answers, write the result JSON        (per build)
  verify   compare rival adapters with the rivals' own CLI/MCP output

Paths come from BENCH_ROOT / arguments; corpora are copied, never modified.
"""
from __future__ import annotations

import argparse
import bisect
import collections
import hashlib
import json
import os
import queue
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

SEED = 20261229
N_TARGETS, N_CALLEES, N_PATHS, BOOT = 40, 20, 15, 2000
REPOS = {
    "ripgrep": ("dev", "rust"), "bat": ("dev", "rust"), "mux": ("dev", "go"), "urfavecli": ("dev", "go"),
    "clap": ("heldout", "rust"), "fd": ("heldout", "rust"), "cobra": ("heldout", "go"), "gin": ("heldout", "go"),
}
EXT = {"rust": ".rs", "go": ".go"}
ROOT = Path(os.environ.get("BENCH_ROOT", "."))
STATE = ROOT / "state" / "systems_callgraph"
TOOLS = ROOT / "tools"
NPM = TOOLS / "npm/node_modules/.bin"


def corpus(repo: str) -> Path:
    return ROOT / ("repos" if REPOS[repo][0] == "dev" else "heldout") / repo


def workcopy(repo: str, tool: str) -> Path:
    """One private copy per tool, so no tool can see another tool's index files."""
    dst = STATE / "copies" / tool / repo
    if not dst.exists():
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(corpus(repo), dst, symlinks=True)
    return dst


def quiet_env(**extra: str) -> dict[str, str]:
    base = STATE / "home"
    env = dict(os.environ, HOME=str(base / "h"), XDG_DATA_HOME=str(base / "d"), XDG_CACHE_HOME=str(base / "c"),
               CODEGRAPH_TELEMETRY="0", DO_NOT_TRACK="1", REPOWISE_TELEMETRY_DISABLED="1",
               REPOWISE_SKIP_EDITOR_SETUP="1")
    for k in ("XDG_DATA_HOME", "XDG_CACHE_HOME", "HOME"):
        Path(env[k]).mkdir(parents=True, exist_ok=True)
    env.update(extra)
    return env


# --------------------------------------------------------------------------- lexing

_RUST = re.compile(
    r"""//[^\n]*|(?P<block>/\*)|(?:b|c)?r(?P<h>\#*)"[\s\S]*?"(?P=h)|(?:b|c)?"(?:\\[\s\S]|[^"\\])*"
    |b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.)|[^'\\\n])'|'[A-Za-z_]\w*|(?P<id>(?:r\#)?[^\W\d]\w*)|\d[\w.]*?(?=\.\.|\W|$)""", re.X)
_GO = re.compile(
    r"""//[^\n]*|/\*[\s\S]*?\*/|`[^`]*`|"(?:\\.|[^"\\\n])*"|'(?:\\.[^']*|[^'\\])'|(?P<id>[^\W\d]\w*)|\d[\w.]*""", re.X)


def identifiers(src: str, lang: str):
    """Yield (offset, name, is_call, is_macro) outside comments and literals."""
    pos, rx, toks, blank = 0, (_RUST if lang == "rust" else _GO), [], []
    while True:
        m = rx.search(src, pos)
        if not m:
            break
        end = m.end()
        if lang == "rust" and m.group("block"):
            depth = 1
            while depth and end < len(src):
                a, b = src.find("/*", end), src.find("*/", end)
                if b < 0:
                    end = len(src)
                    break
                if 0 <= a < b:
                    depth, end = depth + 1, a + 2
                else:
                    depth, end = depth - 1, b + 2
        if m.group("id"):
            toks.append((m.start(), m.group("id")))
        elif not m.group(0)[0].isdigit():
            blank.append((m.start(), end))
        pos = max(end, pos + 1)
    # Code view with literals/comments blanked, for looking at what follows a name.
    parts, at = [], 0
    for a, b in blank:
        parts += [src[at:a], re.sub(r"[^\n]", " ", src[a:b])]
        at = b
    code = "".join(parts + [src[at:]])
    ws = re.compile(r"\s*")
    for off, name in toks:
        i = ws.match(code, off + len(name)).end()
        macro = lang == "rust" and code[i:i + 1] == "!" and code[i + 1:i + 2] != "="
        call = code[i:i + 1] == "("
        opener = {"rust": "::<", "go": "["}[lang]
        if not call and code.startswith(opener, i):
            o, c = ("<", ">") if lang == "rust" else ("[", "]")
            j, depth = i + len(opener), 1
            while j < len(code) and depth and j - i < 400:
                if code[j] == o:
                    depth += 1
                elif code[j] == c and code[j - 1] != "-":
                    depth -= 1
                j += 1
            call = depth == 0 and code[ws.match(code, j).end():][:1] == "("
            if call and lang == "go" and not re.match(r"^\[[\w\s.,*\[\]]+\]$", code[i:j]):
                call = False
        yield off, name.removeprefix("r#"), call, macro


class Text:
    def __init__(self, path: Path):
        self.s = path.read_bytes().decode("utf-8", "replace").replace("\r\n", "\n")
        self.starts = [0] + [m.end() for m in re.finditer("\n", self.s)]

    def pos(self, off: int):
        ln = bisect.bisect_right(self.starts, off) - 1
        return ln, len(self.s[self.starts[ln]:off].encode("utf-16-le")) // 2

    def off(self, line: int, ch: int):
        if line >= len(self.starts):
            return len(self.s)
        a = self.starts[line]
        chunk = self.s[a:a + ch + 8].encode("utf-16-le")[: 2 * ch]
        return a + len(chunk.decode("utf-16-le", "replace"))


# --------------------------------------------------------------------------- LSP

class Lsp:
    def __init__(self, cmd, root: Path, lang: str, env):
        self.p = subprocess.Popen(cmd, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL)
        self.root, self.lang, self.n = root, lang, 0
        self.pending: dict[int, queue.Queue] = {}
        self.lock = threading.Lock()
        self.status, self.messages, self.diags = [], [], {}
        self.progress_open: set = set()
        self.settings = {}
        threading.Thread(target=self._read, daemon=True).start()

    def _send(self, o):
        b = json.dumps(dict(o, jsonrpc="2.0")).encode()
        with self.lock:
            self.p.stdin.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
            self.p.stdin.flush()

    def _read(self):
        f = self.p.stdout
        while True:
            n = 0
            while True:
                h = f.readline()
                if not h:
                    return
                if h == b"\r\n":
                    break
                if h.lower().startswith(b"content-length"):
                    n = int(h.split(b":")[1])
            d = json.loads(f.read(n))
            if "method" not in d:
                q = self.pending.pop(d["id"], None)
                if q:
                    q.put(d)
                continue
            m, a = d["method"], d.get("params") or {}
            if m == "experimental/serverStatus":
                self.status.append(a)
            elif m in ("window/showMessage", "window/logMessage"):
                self.messages.append((a.get("type"), str(a.get("message"))[:400]))
            elif m == "textDocument/publishDiagnostics":
                self.diags[a["uri"]] = a["diagnostics"]
            elif m == "$/progress":
                kind = a["value"].get("kind")
                (self.progress_open.add if kind == "begin" else self.progress_open.discard)(str(a["token"])) \
                    if kind in ("begin", "end") else None
            if "id" in d:
                res = None
                if m == "workspace/configuration":
                    res = [self.settings for _ in a["items"]]
                self._send({"id": d["id"], "result": res})

    def ask(self, method, params):
        self.n += 1
        q = self.pending[self.n] = queue.Queue()
        self._send({"id": self.n, "method": method, "params": params})
        return q

    def call(self, method, params, timeout=600):
        for _ in range(20):
            d = self.ask(method, params).get(timeout=timeout)
            if d.get("error", {}).get("code") in (-32801, -32802, -32800):  # content modified: retry
                time.sleep(0.3)
                continue
            return d
        return d

    def many(self, reqs, width=48):
        """Pipelined requests; returns responses in order, retrying 'content modified'."""
        out, live = [None] * len(reqs), collections.deque()
        for i, (m, a) in enumerate(reqs):
            live.append((i, self.ask(m, a)))
            if len(live) >= width:
                j, q = live.popleft()
                out[j] = q.get(timeout=600)
        while live:
            j, q = live.popleft()
            out[j] = q.get(timeout=600)
        for i, d in enumerate(out):
            if d.get("error", {}).get("code") in (-32801, -32802, -32800):
                out[i] = self.call(*reqs[i])
        return out

    def uri(self, rel):
        return (self.root / rel).as_uri()

    def rel(self, uri):
        from urllib.parse import unquote, urlparse
        try:
            return Path(unquote(urlparse(uri).path)).relative_to(self.root).as_posix()
        except ValueError:
            return None

    def close(self):
        self.p.kill()


def start_oracle(repo: str):
    lang = REPOS[repo][1]
    root = workcopy(repo, "oracle").resolve()
    if lang == "rust":
        env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_BUILD_JOBS="2")
        opts = {"cargo": {"features": "all", "allTargets": True, "buildScripts": {"enable": True}},
                "procMacro": {"enable": True}, "checkOnSave": False, "numThreads": 2,
                "cachePriming": {"enable": False}, "files": {"watcher": "client"}}
        c = Lsp(["rust-analyzer"], root, lang, env)
    else:
        env = dict(os.environ, GOTOOLCHAIN="local", GOMAXPROCS="2")
        opts = {"symbolScope": "workspace"}
        c = Lsp([str(TOOLS / "gobin/gopls")], root, lang, env)
    c.settings = opts
    c.call("initialize", {"processId": os.getpid(), "rootUri": root.as_uri(),
                          "workspaceFolders": [{"uri": root.as_uri(), "name": repo}],
                          "initializationOptions": opts,
                          "capabilities": {"window": {"workDoneProgress": True},
                                           "workspace": {"configuration": True},
                                           "textDocument": {"documentSymbol": {"hierarchicalDocumentSymbolSupport": True},
                                                            "definition": {"linkSupport": True}},
                                           "experimental": {"serverStatusNotification": True}}})
    c._send({"method": "initialized", "params": {}})
    t0 = time.time()
    if lang == "rust":
        calm = 0  # quiescent can flicker while build scripts load: require 5 calm seconds
        while calm < 10:
            if time.time() - t0 > 900:
                raise RuntimeError("rust-analyzer did not become quiescent")
            time.sleep(0.5)
            calm = calm + 1 if c.status and c.status[-1].get("quiescent") and not c.progress_open else 0
    else:
        time.sleep(3)
        while c.progress_open and time.time() - t0 < 300:
            time.sleep(0.5)
    return c, round(time.time() - t0, 1)


# --------------------------------------------------------------------------- truth

def spots(result):
    """Definition/implementation results -> [(uri, selection line)]"""
    if not result:
        return []
    if isinstance(result, dict):
        result = [result]
    out = []
    for r in result:
        if "targetUri" in r:
            out.append((r["targetUri"], r["targetSelectionRange"]["start"]["line"] + 1))
        else:
            out.append((r["uri"], r["range"]["start"]["line"] + 1))
    return sorted(set(out))


def build_truth(repo: str) -> dict:
    split, lang = REPOS[repo]
    c, load_s = start_oracle(repo)
    root = c.root
    ls = subprocess.run(["git", "ls-files", "-z"], cwd=root, capture_output=True, text=True).stdout.split("\0")
    files = [f for f in ls if f.endswith(EXT[lang]) and (root / f).is_file() and not (root / f).is_symlink()]
    texts = {f: Text(root / f) for f in files}
    if lang == "go":  # gopls keeps type-checked packages in memory only for open files
        for f in files:
            c._send({"method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": c.uri(f), "languageId": "go", "version": 1, "text": (root / f).read_bytes().decode("utf-8", "replace")}}})
    res = c.many([("textDocument/documentSymbol", {"textDocument": {"uri": c.uri(f)}}) for f in files])
    defs, sym_err = [], []
    for f, r in zip(files, res):
        if "error" in r:
            sym_err.append(f)
            continue
        t = texts[f]

        def walk(items, owner, in_trait):
            for s in items or []:
                kind, name = s["kind"], s["name"]
                if kind in (6, 12):
                    own = owner
                    bare = name
                    if lang == "go" and (m := re.match(r"^\(\*?([\w]+)(?:\[.*\])?\)\.(\w+)$", name)):
                        own, bare = m.group(1), m.group(2)
                    a, b = s["range"]["start"], s["range"]["end"]
                    body = t.s[t.off(a["line"], a["character"]):t.off(b["line"], b["character"])].rstrip()
                    has_body = body.endswith("}") if lang == "rust" else body.startswith("func")
                    if lang == "go" and kind == 6 and in_trait:
                        has_body = False
                    if bare != "_":
                        defs.append({"file": f, "name": bare.removeprefix("r#"), "owner": own, "line": s["selectionRange"]["start"]["line"] + 1,
                                     "start": a["line"] + 1, "end": b["line"] + 1, "body": has_body, "abstract": in_trait})
                    walk(s.get("children"), None, False)
                else:
                    own = owner
                    if kind == 19 and name.startswith("impl"):
                        n = re.sub(r"^impl\s*(<.*?>\s)?", "", name)
                        n = re.sub(r"&?'\w+\s*(mut\s+)?|&|\bmut\s+", "", n.split(" for ")[-1])
                        own = re.sub(r"<.*", "", n).strip().split("::")[-1].strip()
                    elif kind in (5, 10, 11, 23):
                        own = name
                    elif kind == 2:
                        own = None
                    walk(s.get("children"), own, kind == 11)
        walk(r["result"], None, False)
    for i, d in enumerate(defs):
        d["id"] = i
    by_loc = {(d["file"], d["line"], d["name"]): d["id"] for d in defs}
    index = DefIndex(defs)
    body_names = {d["name"] for d in defs if d["body"]}
    all_names = {d["name"] for d in defs}
    aliases = set()
    if lang == "rust":
        for t in texts.values():
            aliases |= set(re.findall(r"\bas\s+([a-zA-Z]\w*)\s*[,;}]", t.s)) - {"_"}
    sites = []
    for f, t in texts.items():
        for off, name, call, macro in identifiers(t.s, lang):
            if macro or not ((call and name in all_names | aliases) or (not call and name in body_names)):
                continue
            ln, ch = t.pos(off)
            if (f, ln + 1, name) in by_loc and re.search(r"\b(fn|func)\b[^{;]*$", t.s[t.starts[ln]:off]):
                continue
            if lang == "go" and (f, ln + 1, name) in by_loc and not defs[by_loc[(f, ln + 1, name)]]["body"]:
                continue
            sites.append((f, ln, ch, name, call))
    t0 = time.time()
    where = [{"textDocument": {"uri": c.uri(f)}, "position": {"line": ln, "character": ch}} for f, ln, ch, _, _ in sites]
    ans = c.many([("textDocument/definition", w) for w in where])
    stats = collections.Counter()
    impl_need, resolved = {}, []
    # Out-of-repo definitions count as dispatch only when they sit inside a trait/interface.
    ext_uris = {}
    for (_, _, _, name, _), a in zip(sites, ans):
        if name in body_names:
            for uri, line in spots(a.get("result")):
                if c.rel(uri) is None:
                    ext_uris.setdefault(uri, None)
    for uri, r in zip(ext_uris, c.many([("textDocument/documentSymbol", {"textDocument": {"uri": u}}) for u in ext_uris], width=8)):
        spans, todo = [], list(r.get("result") or [])
        stats["external_symbol_errors"] += "error" in r
        while todo:
            x = todo.pop()
            if x["kind"] == 11:
                spans.append((x["range"]["start"]["line"] + 1, x["range"]["end"]["line"] + 1))
            todo += x.get("children") or []
        ext_uris[uri] = spans
    for i, ((f, ln, ch, name, call), a) in enumerate(zip(sites, ans)):
        locs = spots(a.get("result"))
        ids, first, ext_abstract = set(), None, False
        for uri, line in locs:
            rel = c.rel(uri)
            first = first or f"{rel or uri}:{line}"
            if rel is None:
                ext_abstract |= any(x <= line <= y for x, y in ext_uris.get(uri) or ())
            if rel:
                hit = by_loc.get((rel, line, name))
                if hit is None and name in aliases:
                    hit = next((d["id"] for d in defs if d["file"] == rel and d["line"] == line), None)
                if hit is not None:
                    ids.add(hit)
        state = "unresolved" if not locs else "in" if ids else "out"
        if call:
            stats["call_sites"] += 1
            stats["call_" + state] += 1
            stats["call_multi"] += len(locs) > 1
            stats["errors"] += "error" in a
        # Trait/interface dispatch: ask the server which bodies the call may land on.
        if state != "unresolved" and name in body_names and (ext_abstract or any(defs[x]["abstract"] or not defs[x]["body"] for x in ids)):
            impl_need.setdefault((first, name), i)
        resolved.append((ids, state, first, len(locs)))
    keys = list(impl_need)
    impl = c.many([("textDocument/implementation", where[impl_need[k]]) for k in keys])
    impl_of = {}
    for k, a in zip(keys, impl):
        hits = set()
        for uri, line in spots(a.get("result")):
            rel = c.rel(uri)
            h = by_loc.get((rel, line, k[1])) if rel else None
            if h is not None and defs[h]["body"]:
                hits.add(h)
        impl_of[k] = hits
    # Site table: caller def (None = file scope), name, call?, hard targets, soft targets, state
    table = []
    for (f, ln, ch, name, call), (ids, state, first, n) in zip(sites, resolved):
        caller = index.enclosing(f, ln + 1)
        bodied = {x for x in ids if defs[x]["body"]}
        hard = bodied if call and n == 1 else set()
        soft = (ids - hard) | (impl_of.get((first, name), set()) - hard)
        table.append([f, ln + 1, caller, name, int(call), sorted(hard), sorted(soft), state])
    truth = {"repo": repo, "split": split, "lang": lang, "defs": defs, "sites": table}
    g = Graph(truth)
    truth["questions"] = sample_questions(truth, g)
    # Cross-check on the sampled targets with a second server feature.
    agree = collections.Counter()
    for q in truth["questions"]["callers"]:
        d = defs[q["target"]]
        t = texts[d["file"]]
        line = t.s[t.starts[d["line"] - 1]:].split("\n", 1)[0]
        col = re.search(r"\b(?:fn|func)\b.*?\b(?:r#)?(" + re.escape(d["name"]) + r")\b", line)
        pos = {"line": d["line"] - 1, "character": col.start(1) if col else 0}
        items = c.call("textDocument/prepareCallHierarchy", {"textDocument": {"uri": c.uri(d["file"])}, "position": pos}).get("result") or []
        got = set()
        for it in items[:1]:
            for inc in c.call("callHierarchy/incomingCalls", {"item": it}).get("result") or []:
                rel = c.rel(inc["from"]["uri"])
                if rel:
                    for r in inc["fromRanges"]:
                        got.add(index.enclosing(rel, r["start"]["line"] + 1))
        got.discard(None)
        hard = {x for x in g.callers[d["id"]]}
        agree["prepared"] += bool(items)
        agree["both"] += len(got & hard)
        agree["definition_only"] += len(hard - got)
        extra = got - hard
        agree["incoming_only_soft"] += sum(x in g.soft_callers[d["id"]] for x in extra)
        agree["incoming_only_unexplained"] += sum(x not in g.soft_callers[d["id"]] for x in extra)
    check = ["cargo", "check", "--offline", "--workspace", "--all-features", "--all-targets", "--keep-going"] if lang == "rust" else ["go", "vet", "./..."]
    chk = subprocess.run(check, cwd=root, capture_output=True, text=True, env=dict(os.environ, CARGO_BUILD_JOBS="2"))
    if lang == "go":
        time.sleep(3)  # let diagnostics of the opened files arrive
    truth["health"] = {
        "open_file_errors": sum(x.get("severity") == 1 for v in c.diags.values() for x in v),
        "compiler_check": {"exit": chk.returncode, "errors": sorted({x[:160] for x in chk.stderr.splitlines() if x.startswith("error")})[:5]},
        "load_seconds": load_s, "resolve_seconds": round(time.time() - t0, 1), "files": len(files),
        "documentSymbol_errors": len(sym_err), "definitions": len(defs), "definitions_with_body": sum(d["body"] for d in defs),
        "sites": dict(stats), "call_edges": sum(len(v) for v in g.callers.values()),
        "server_status": c.status[-1] if c.status else None,
        "server_errors": sorted({m for k, m in c.messages if k == 1})[:8],
        "dispatch_declarations": len(keys), "call_hierarchy_crosscheck": dict(agree)}
    c.close()
    return truth


class DefIndex:
    """Maps a tool's (file, line, name) to a definition of the language server."""

    def __init__(self, defs):
        self.defs = defs
        self.by_file = collections.defaultdict(list)
        for d in defs:
            self.by_file[d["file"]].append(d)

    def enclosing(self, file, line):
        c = [d for d in self.by_file.get(file, ()) if d["start"] <= line <= d["end"] and d["body"]]
        return min(c, key=lambda d: d["end"] - d["start"])["id"] if c else None

    def find(self, file, line, name=None, strict=False):
        """strict: the row names a definition. Otherwise fall back to the enclosing function."""
        ds = self.by_file.get(file, ())
        if name:
            c = [d for d in ds if d["name"] == name and d["start"] <= line <= d["end"]]
            if c:
                return min(c, key=lambda d: (d["end"] - d["start"]))["id"]
            c = [d for d in ds if d["name"] == name and abs(d["line"] - line) <= 3]
            if c:
                return min(c, key=lambda d: abs(d["line"] - line))["id"]
        return None if strict else self.enclosing(file, line)


class Graph:
    def __init__(self, truth):
        n = len(truth["defs"])
        self.callers = {i: set() for i in range(n)}
        self.callees = {i: set() for i in range(n)}
        self.soft_callers = {i: set() for i in range(n)}
        self.soft_callees = {i: set() for i in range(n)}
        self.unresolved = collections.defaultdict(set)      # caller -> names it uses that nobody can bind
        self.resolved_names = collections.defaultdict(set)  # caller -> names it calls that are bound
        self.top = collections.defaultdict(set)             # file -> targets used at file scope
        self.top_unresolved = collections.defaultdict(set)
        for f, _, caller, name, call, hard, soft, state in truth["sites"]:
            if caller is None:
                self.top[f] |= set(hard) | set(soft)
                if state == "unresolved":
                    self.top_unresolved[f].add(name)
                continue
            if state == "unresolved":
                self.unresolved[caller].add(name)
            elif call:
                self.resolved_names[caller].add(name)
            for t in hard:
                self.callers[t].add(caller)
                self.callees[caller].add(t)
            for t in soft:
                self.soft_callers[t].add(caller)
                self.soft_callees[caller].add(t)
        for i in range(n):
            self.soft_callers[i] -= self.callers[i]
            self.soft_callees[i] -= self.callees[i]


def sample_questions(truth, g):
    rng = random.Random(f"{SEED}-{truth['repo']}")
    defs = truth["defs"]
    count = collections.Counter(d["name"] for d in defs)
    pool = [d["id"] for d in defs if d["body"] and g.callers[d["id"]] - {d["id"]}]
    uniq = [i for i in pool if count[defs[i]["name"]] == 1]
    over = [i for i in pool if count[defs[i]["name"]] > 1]
    rng.shuffle(uniq)
    rng.shuffle(over)
    half = N_TARGETS // 2
    nu, no = min(half, len(uniq)), min(half, len(over))
    nu, no = min(len(uniq), N_TARGETS - no), min(len(over), N_TARGETS - nu)
    callers = [{"target": i, "stratum": "unique"} for i in uniq[:nu]] + [{"target": i, "stratum": "overloaded"} for i in over[:no]]
    cpool = [d["id"] for d in defs if d["body"] and g.callees[d["id"]] - {d["id"]}]
    callees = [{"source": i} for i in rng.sample(cpool, min(N_CALLEES, len(cpool)))]
    # Paths: random start, end drawn among definitions whose SHORTEST true chain has exactly `hops` calls.
    paths, seen = [], set()
    for hops in (2, 3, 4):
        starts = cpool[:]
        rng.shuffle(starts)
        got = 0
        for a in starts:
            level, dist = [a], {a: 0}
            for h in range(1, hops + 1):
                nxt = sorted({y for x in level for y in g.callees[x] if y not in dist})
                dist.update((y, h) for y in nxt)
                level = nxt
            if level and got < N_PATHS // 3:
                z = rng.choice(level)
                if (a, z) not in seen:
                    seen.add((a, z))
                    paths.append({"from": a, "to": z, "hops": hops})
                    got += 1
    return {"callers": callers, "callees": callees, "paths": paths}


def truth_path(repo):
    base = STATE if REPOS[repo][0] == "dev" else ROOT / "sealed/systems_callgraph"
    return base / "truth" / f"{repo}.json"


def answers_path(repo, tool):
    base = STATE if REPOS[repo][0] == "dev" else ROOT / "sealed/systems_callgraph"
    return base / "answers" / repo / f"{tool}.json"


def save(path: Path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(obj, indent=None, separators=(",", ":")))


# --------------------------------------------------------------------------- rivals

RIVALS = ("codegraph", "cbm", "repowise", "graphify", "ast-grep", "rg-w")


def run(cmd, cwd, env, timeout=900):
    r = subprocess.run([str(x) for x in cmd], cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    if r.returncode:
        raise RuntimeError(f"{Path(str(cmd[0])).name} exit {r.returncode}: {(r.stderr or r.stdout)[-400:]}")
    return r.stdout


def cbm_env(repo):
    return quiet_env(HOME=str(TOOLS / "cbmhome"), CBM_CACHE_DIR=str(STATE / "cbm_cache" / repo))


def index_rival(repo, tool):
    """Build the rival's own index with its documented command; return its stored call graph.

    nodes: id -> (file, start, end, bare name); edges: (caller id, callee id).
    The store holds the same edges the rival's callers/callees commands print (see `verify`), without
    their display caps, so every rival is asked by exact file + line.
    """
    root = workcopy(repo, tool).resolve()
    if tool == "codegraph":
        if not (root / ".codegraph").exists():
            run([NPM / "codegraph", "init", "-y", "."], root, quiet_env())
        db = sqlite3.connect(root / ".codegraph/codegraph.db")
        nodes = {i: (f, a, b, n) for i, f, a, b, n in db.execute("select id,file_path,start_line,end_line,name from nodes")}
        edges = set(db.execute("select source,target from edges where kind='calls'"))
    elif tool == "cbm":
        env = cbm_env(repo)
        dbf = Path(env["CBM_CACHE_DIR"]) / f"{repo}.db"
        if not dbf.exists():
            dbf.parent.mkdir(parents=True, exist_ok=True)
            with Mcp([TOOLS / "cbm/bin/codebase-memory-mcp"], root, env) as m:
                m.call("index_repository", {"repo_path": str(root), "name": repo, "mode": "full"}, timeout=900)
        db = sqlite3.connect(dbf)
        nodes = {i: (f, a, b, n) for i, f, a, b, n in db.execute("select id,file_path,start_line,end_line,name from nodes")}
        edges = set(db.execute("select source_id,target_id from edges where type='CALLS'"))
    elif tool == "repowise":
        if not (root / ".repowise/wiki.db").exists():
            run([TOOLS / "repowise/bin/repowise", "init", "--no-prose", "-y", "--no-hook", "--no-editor-setup", "--no-claude-md",
                 "--embedder", "mock", "."], root, quiet_env())
        db = sqlite3.connect(root / ".repowise/wiki.db")
        nodes = {i: (f or "", a or 0, b or 0, (n or "").split(".")[-1].split("::")[-1]) for i, f, a, b, n in db.execute(
            "select node_id,file_path,start_line,end_line,name from graph_nodes")}
        edges = set(db.execute("select source_node_id,target_node_id from graph_edges where edge_type='calls'"))
    elif tool == "graphify":
        gf = root / "graphify-out/graph.json"
        if not gf.exists():
            run([TOOLS / "graphify/bin/graphify", "update", ".", "--no-cluster"], root, quiet_env())
        g = json.loads(gf.read_text())
        nodes = {}
        for n in g["nodes"]:
            m = re.match(r"L(\d+)", n.get("source_location") or "")
            line = int(m.group(1)) if m else 0
            nodes[n["id"]] = (n.get("source_file") or "", line, line, n["label"].removesuffix("()").split(".")[-1].split("::")[-1])
        edges = {(e["source"], e["target"]) for e in g.get("links") or g.get("edges") if e["relation"] == "calls"}
    return nodes, {(a, b) for a, b in edges if a in nodes and b in nodes}


def answer_graph(truth, nodes, edges):
    defs, ix = truth["defs"], DefIndex(truth["defs"])
    of_def = collections.defaultdict(list)
    for i, (f, a, b, n) in nodes.items():
        d = ix.find(f, a, n, strict=True)
        if d is not None:
            of_def[d].append(i)
    inc, out = collections.defaultdict(set), collections.defaultdict(set)
    for a, b in edges:
        inc[b].add(a)
        out[a].add(b)
    row = lambda i: [nodes[i][0], nodes[i][1], nodes[i][3], None]
    ans = {"callers": [], "callees": [], "paths": []}
    for q in truth["questions"]["callers"]:
        ids = of_def.get(q["target"], [])
        ans["callers"].append({"found": bool(ids), "rows": sorted((row(x) for i in ids for x in inc[i]), key=str)})
    for q in truth["questions"]["callees"]:
        ids = of_def.get(q["source"], [])
        ans["callees"].append({"found": bool(ids), "rows": sorted((row(x) for i in ids for x in out[i]), key=str)})
    for q in truth["questions"]["paths"]:
        ans["paths"].append({"found": bool(of_def.get(q["from"]) and of_def.get(q["to"])),
                             "chain": bfs(of_def.get(q["from"], []), set(of_def.get(q["to"], [])), out, row)})
    return ans


def bfs(starts, goals, out, row, limit=8):
    prev = {s: None for s in starts}
    level = sorted(starts, key=str)
    for _ in range(limit):
        nxt = []
        for x in level:
            for y in sorted(out[x], key=str):
                if y not in prev:
                    prev[y] = x
                    nxt.append(y)
                    if y in goals:
                        chain = [y]
                        while prev[chain[-1]] is not None:
                            chain.append(prev[chain[-1]])
                        return [row(i) for i in reversed(chain)]
        level = nxt
    return None


def answer_ast_grep(repo, truth):
    lang, defs = truth["lang"], truth["defs"]
    root = workcopy(repo, "ast-grep").resolve()
    rule = {"id": "c", "language": "Go" if lang == "go" else "Rust",
            "rule": {"kind": "call_expression", "has": {"field": "function", "pattern": "$F"}}}
    out = run([NPM / "ast-grep", "scan", "--no-ignore", "hidden", "--inline-rules", json.dumps(rule), "--json=stream", "."], root, quiet_env())
    ix, by_name = DefIndex(defs), collections.defaultdict(list)
    for d in defs:
        if d["body"]:
            by_name[d["name"]].append(d["id"])
    row = lambda i: [defs[i]["file"], defs[i]["line"], defs[i]["name"], None]
    sites = []
    for x in map(json.loads, out.splitlines()):
        fn = x["metaVariables"]["single"]["F"]
        text = re.sub(r"::<[\s\S]*>$" if lang == "rust" else r"\[[\s\S]*\]$", "", fn["text"])
        m = re.search(r"([A-Za-z_]\w*)\s*$", text)
        if m:
            sites.append((x["file"].removeprefix("./"), fn["range"]["end"]["line"] + 1, m.group(1)))
    out_edges, at_name = collections.defaultdict(set), collections.defaultdict(list)
    for f, line, name in sites:
        at_name[name].append((f, line))
        c = ix.enclosing(f, line)
        if c is not None:
            out_edges[c] |= set(by_name.get(name, ()))
    qs = truth["questions"]
    return {"callers": [{"found": True, "rows": [[f, l, None, None] for f, l in at_name[defs[q["target"]]["name"]]]} for q in qs["callers"]],
            "callees": [{"found": True, "rows": [row(i) for i in sorted(out_edges[q["source"]])]} for q in qs["callees"]],
            "paths": [{"found": True, "chain": bfs([q["from"]], {q["to"]}, out_edges, row)} for q in qs["paths"]]}


def answer_rg(repo, truth):
    defs, lang = truth["defs"], truth["lang"]
    root = workcopy(repo, "rg-w").resolve()
    ans = []
    for q in truth["questions"]["callers"]:
        n = defs[q["target"]]["name"]
        out = subprocess.run(["rg", "-nw", "--no-heading", "--sort", "path", "-g", "*" + EXT[lang], "--", n, "."], cwd=root, capture_output=True, text=True)
        if out.returncode > 1:
            raise RuntimeError(out.stderr[-300:])
        rows = []
        for l in out.stdout.splitlines():
            f, ln, text = l.split(":", 2)
            if not re.search(r"\b(fn|func)\s+(\([^)]*\)\s*)?(r#)?" + re.escape(n) + r"\b", text):
                rows.append([f.removeprefix("./"), int(ln), None, None])
        ans.append({"found": True, "rows": rows})
    return {"callers": ans, "callees": None, "paths": None}


class Mcp:
    def __init__(self, cmd, cwd, env):
        self.p = subprocess.Popen([str(x) for x in cmd], cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True)
        self.q, self.n = queue.Queue(), 0
        threading.Thread(target=lambda: ([self.q.put(l) for l in self.p.stdout], self.q.put(None)), daemon=True).start()
        self.info = self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})["result"]
        self.p.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        self.p.stdin.flush()

    def rpc(self, method, params, timeout=120):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        end = time.time() + timeout
        while True:
            line = self.q.get(timeout=max(0.1, end - time.time()))
            if line is None:
                raise RuntimeError("server closed")
            if not line.strip():
                continue
            d = json.loads(line)
            if d.get("id") == self.n and "method" not in d:
                return d

    def call(self, tool, args, timeout=120):
        d = self.rpc("tools/call", {"name": tool, "arguments": args}, timeout)
        if "error" in d or d["result"].get("isError"):
            raise RuntimeError(json.dumps(d.get("error") or d["result"])[:400])
        return "\n".join(c.get("text", "") for c in d["result"]["content"])

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.p.stdin.close()
            self.p.wait(10)
        except Exception:
            self.p.kill()


def cmd_rivals(repo, tools):
    truth = json.loads(truth_path(repo).read_text())
    for tool in tools:
        t0 = time.time()
        try:
            if tool == "ast-grep":
                ans = answer_ast_grep(repo, truth)
            elif tool == "rg-w":
                ans = answer_rg(repo, truth)
            else:
                nodes, edges = index_rival(repo, tool)
                ans = answer_graph(truth, nodes, edges)
                ans["store"] = {"nodes": len(nodes), "call_edges": len(edges)}
            ans["status"] = "ok"
        except Exception as e:  # recorded as an error, never as a silent zero
            ans = {"status": f"error: {type(e).__name__}: {str(e)[:400]}"}
        save(answers_path(repo, tool), ans)
        print(repo, tool, ans["status"], ans.get("store"), f"{time.time() - t0:.1f}s", flush=True)


# --------------------------------------------------------------------------- codaris

UNSUPPORTED = re.compile(r"no TypeScript, JavaScript or Python|not supported|unsupported", re.I)


def cmd_codaris(repo, binary, label, fresh=True):
    truth = json.loads(truth_path(repo).read_text())
    defs, lang = truth["defs"], truth["lang"]
    if fresh:
        shutil.rmtree(STATE / "copies" / f"codaris-{label}" / repo, ignore_errors=True)
        shutil.rmtree(STATE / "codaris-home" / label / repo, ignore_errors=True)
    root = workcopy(repo, f"codaris-{label}").resolve()
    home = STATE / "codaris-home" / label / repo
    env = quiet_env(HOME=str(home), XDG_DATA_HOME=str(home / "d"), XDG_CACHE_HOME=str(home / "c"))
    for k in ("HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        Path(env[k]).mkdir(parents=True, exist_ok=True)
    run([binary, "index"], root, env)
    at = lambda i: f"{defs[i]['file']}:{defs[i]['line']}"
    trace = {"callers": [], "callees": [], "paths": []}
    invest, ctx, errors = [], [], collections.Counter()
    unsupported = collections.Counter()

    def ask(kind, m, tool, args):
        try:
            text = m.call(tool, args)
        except Exception as e:
            errors[kind] += 1
            return {"error": str(e)[:300]}
        try:
            d = json.loads(text)
        except ValueError:
            errors[kind] += 1
            return {"error": "not json: " + text[:200]}
        if UNSUPPORTED.search(" ".join(map(str, d.get("notes") or []))):
            unsupported[kind] += 1
        return d

    ent = lambda e: [e["path"], e["line"], re.split(r"\.|::", e["name"])[-1]] if e else [None, 0, None]

    def chain(steps):
        """Ordered from->to steps to a node list; None when the steps do not join up."""
        if not steps:
            return None
        nodes = [ent(steps[0][0])]
        for a, b in steps:
            if ent(a) != nodes[-1]:
                return None
            nodes.append(ent(b))
        return [n + [None] for n in nodes]

    with Mcp([binary, "mcp"], root, env) as m:
        for q in truth["questions"]["callers"]:
            d = ask("trace_callers", m, "codaris_trace", {"relationship": "callers", "symbol": at(q["target"]), "limit": 5000, "format": "json"})
            rows = []
            for r in d.get("rows") or []:
                e = r.get("from")
                rows.append((ent(e) if e else [r["path"], r["line"], None]) + [r.get("tier")])
            trace["callers"].append({"found": bool(d.get("definitions")), "rows": rows, "truncated": d.get("truncated"),
                                     "notes": d.get("notes"), "error": d.get("error")})
            t = defs[q["target"]]
            sym = f"{t['owner']}{'::' if lang == 'rust' else '.'}{t['name']}" if t["owner"] else t["name"]
            d = ask("context", m, "codaris_context", {"task": f"who calls `{sym}`", "budget_tokens": 8000, "format": "json"})
            ctx.append({"found": True, "truncated": d.get("truncated"), "error": d.get("error"),
                        "rows": [[e["path"], e["line"], None, e.get("tier")] for e in d.get("evidence") or [] if "call" in e["kind"]]})
        for q in truth["questions"]["callees"]:
            d = ask("trace_callees", m, "codaris_trace", {"relationship": "callees", "symbol": at(q["source"]), "limit": 5000, "format": "json"})
            trace["callees"].append({"found": bool(d.get("definitions")), "notes": d.get("notes"), "error": d.get("error"),
                                     "rows": [ent(e) + [r.get("tier")] for r in d.get("rows") or [] for e in r.get("to") or []]})
        for q in truth["questions"]["paths"]:
            d = ask("trace_path", m, "codaris_trace", {"relationship": "path", "from": at(q["from"]), "symbol": at(q["to"]), "format": "json"})
            steps = [(r.get("from"), (r.get("to") or [None])[0]) for r in d.get("rows") or [] if r.get("tier") != "unresolved"]
            got = chain(steps)
            trace["paths"].append({"found": bool(d.get("definitions")), "chain": got, "notes": d.get("notes"), "error": d.get("error"),
                                   "broken": bool(steps) and got is None})
            d = ask("investigate", m, "codaris_investigate", {"from": at(q["from"]), "to": at(q["to"]), "budget_tokens": 8000, "format": "json"})
            hops = (d.get("paths") or [{}])[0].get("hops") or []
            got = chain([(h["from"], h["to"]) for h in hops])
            invest.append({"found": bool(d.get("from") and d.get("to")), "chain": got, "notes": d.get("notes"), "error": d.get("error"),
                           "broken": bool(hops) and got is None})
        version = m.info.get("serverInfo", {}).get("version")
    meta = {
        "status": "ok", "version": version,
        "binary_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "corpus_sha": subprocess.run(["git", "-C", str(corpus(repo)), "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip(),
        "oracle_sha256": hashlib.sha256(truth_path(repo).read_bytes()).hexdigest(),
        "errors": dict(errors), "unsupported": dict(unsupported),
    }
    save(answers_path(repo, f"codaris-{label}"), dict(trace, **meta))
    save(answers_path(repo, f"codaris-{label}.investigate"), {"callers": None, "callees": None, "paths": invest, **meta})
    save(answers_path(repo, f"codaris-{label}.context"), {"callers": ctx, "callees": None, "paths": None, **meta})
    print(repo, label, meta, flush=True)


# --------------------------------------------------------------------------- scoring

def judge_callers(truth, g, ix, target, rows):
    """tp/fp/fn over distinct caller functions.

    Not judged (neither right nor wrong): a function that only passes the target as a value, may reach it by
    trait/interface dispatch (also when a tool links the bodiless declaration itself), or names it in code the language server cannot bind (inactive cfg, macro bodies);
    file-scope uses, which have no caller function.
    """
    name = truth["defs"][target]["name"]
    tp, fp, neutral, wrong_owner = set(), set(), 0, 0
    for f, line, nm, _ in rows:
        c = ix.find(f, line, nm)
        if c is None:
            if target in g.top[f] or name in g.top_unresolved[f]:
                neutral += 1
            else:
                fp.add((f, line))
        elif c in g.callers[target]:
            tp.add(c)
        elif c in g.soft_callers[target] or name in g.unresolved[c] or (not truth["defs"][c]["body"] and truth["defs"][c]["name"] == name):
            neutral += 1
        elif c not in fp:
            fp.add(c)
            wrong_owner += name in g.resolved_names[c]
    return {"tp": len(tp), "fp": len(fp), "fn": len(g.callers[target]) - len(tp), "neutral": neutral, "wrong_owner": wrong_owner}


def judge_callees(truth, g, ix, source, rows):
    """Rows that are not an in-repo function definition (types, externals) are outside the question."""
    tp, fp, neutral, dropped = set(), set(), 0, 0
    for f, line, nm, _ in rows:
        t = ix.find(f, line, nm, strict=True)
        if t is None:
            dropped += 1
        elif t in g.callees[source]:
            tp.add(t)
        elif t in g.soft_callees[source] or truth["defs"][t]["name"] in g.unresolved[source] or not truth["defs"][t]["body"]:
            neutral += 1
        else:
            fp.add(t)
    return {"tp": len(tp), "fp": len(fp), "fn": len(g.callees[source]) - len(tp), "neutral": neutral, "dropped": dropped}


def judge_path(g, ix, q, chain):
    if not chain:
        return {"answered": 0, "valid": 0, "valid_dispatch": 0}
    ids = [ix.find(f, l, n, strict=n is not None) for f, l, n, _ in chain]
    ends = ids[0] == q["from"] and ids[-1] == q["to"]
    hard = ends and all(b in g.callees.get(a, ()) for a, b in zip(ids, ids[1:]))
    soft = ends and all(b in g.callees.get(a, ()) or b in g.soft_callees.get(a, ()) for a, b in zip(ids, ids[1:]))
    return {"answered": 1, "valid": int(hard), "valid_dispatch": int(soft)}


def prf(items):
    s = {k: sum(x[k] for x in items) for k in ("tp", "fp", "fn")}
    p = s["tp"] / (s["tp"] + s["fp"]) if s["tp"] + s["fp"] else None
    r = s["tp"] / (s["tp"] + s["fn"]) if s["tp"] + s["fn"] else None
    f = 2 * s["tp"] / (2 * s["tp"] + s["fp"] + s["fn"]) if s["tp"] + s["fp"] + s["fn"] else None
    mf = [2 * x["tp"] / (2 * x["tp"] + x["fp"] + x["fn"]) for x in items if x["tp"] + x["fp"] + x["fn"]]
    out = {"n": len(items), "P": p, "R": r, "F1": f, "macroF1": sum(mf) / len(mf) if mf else None, **s,
           "neutral": sum(x["neutral"] for x in items)}
    if items and "wrong_owner" in items[0]:
        out["wrong_owner"] = sum(x["wrong_owner"] for x in items)
    return {k: round(v, 4) if isinstance(v, float) else v for k, v in out.items()}


def f1_of(items):
    d = sum(2 * x["tp"] + x["fp"] + x["fn"] for x in items)
    return 2 * sum(x["tp"] for x in items) / d if d else 0.0


def paired_ci(a, b, stat):
    rng = random.Random(SEED)
    n, ds = len(a), []
    for _ in range(BOOT):
        idx = [rng.randrange(n) for _ in range(n)]
        ds.append(stat([a[i] for i in idx]) - stat([b[i] for i in idx]))
    ds.sort()
    return {"diff": round(stat(a) - stat(b), 4), "ci95": [round(ds[int(.025 * BOOT)], 4), round(ds[int(.975 * BOOT) - 1], 4)]}


def cmd_score(label, out, repos):
    base = f"codaris-{label}"
    variants = {base: (base, None), f"{base}[inferred-only]": (base, "inferred"),
                f"{base}.investigate": (f"{base}.investigate", None), f"{base}.context": (f"{base}.context", None)}
    variants.update({t: (t, None) for t in RIVALS})
    items = {v: {"callers": {}, "callees": {}, "paths": {}} for v in variants}
    report = {"benchmark": "systems_callgraph", "label": label, "seed": SEED, "repos": {}, "tool_status": {}, "dev_detail": {}}
    for repo in repos:
        truth = json.loads(truth_path(repo).read_text())
        g, ix, qs, defs = Graph(truth), DefIndex(truth["defs"]), truth["questions"], truth["defs"]
        dev = truth["split"] == "dev"
        report["repos"][repo] = {"split": truth["split"], "lang": truth["lang"], "oracle": truth["health"],
                                 "questions": {"callers": dict(collections.Counter(q["stratum"] for q in qs["callers"])),
                                               "caller_edges": sum(len(g.callers[q["target"]]) for q in qs["callers"]),
                                               "callees": len(qs["callees"]), "callee_edges": sum(len(g.callees[q["source"]]) for q in qs["callees"]),
                                               "paths": len(qs["paths"])}, "tools": {}}
        key = lambda i: f"{defs[i]['file']}:{defs[i]['line']} {defs[i]['owner'] + '.' if defs[i]['owner'] else ''}{defs[i]['name']}"
        detail = {"callers": [{"target": key(q["target"]), "stratum": q["stratum"], "truth": sorted(map(key, g.callers[q["target"]]))[:25],
                               "truth_n": len(g.callers[q["target"]]), "tools": {}} for q in qs["callers"]],
                  "callees": [{"source": key(q["source"]), "truth": sorted(map(key, g.callees[q["source"]]))[:25], "tools": {}} for q in qs["callees"]],
                  "paths": [{"from": key(q["from"]), "to": key(q["to"]), "hops": q["hops"], "tools": {}} for q in qs["paths"]]}
        full = {}
        for v, (src, only) in variants.items():
            fp = answers_path(repo, src)
            a = json.loads(fp.read_text()) if fp.exists() else {"status": "missing"}
            st = {"status": a["status"], "errors": a.get("errors"), "unsupported": a.get("unsupported"), "version": a.get("version"), "binary_sha256": a.get("binary_sha256"), "corpus_sha": a.get("corpus_sha"), "oracle_sha256": a.get("oracle_sha256")}
            report["tool_status"].setdefault(v, {})[repo] = {k: x for k, x in st.items() if x}
            if a["status"] != "ok":
                continue
            keep = lambda rows: [r for r in rows if (r[3] == only if only else r[3] != "unresolved")]
            res = {}
            if a.get("callers") is not None:
                js = [judge_callers(truth, g, ix, q["target"], keep(x["rows"])) for q, x in zip(qs["callers"], a["callers"])]
                items[v]["callers"][repo] = [dict(j, stratum=q["stratum"]) for j, q in zip(js, qs["callers"])]
                res["callers"] = prf(js)
                for s in ("unique", "overloaded"):
                    res["callers_" + s] = prf([j for j, q in zip(js, qs["callers"]) if q["stratum"] == s])
                res["targets_not_found"] = sum(not x["found"] for x in a["callers"])
                for d, j, x in zip(detail["callers"], js, a["callers"]):
                    d["tools"][v] = [j["tp"], j["fp"], j["fn"], j["wrong_owner"]]
                    if "codaris" in v and only is None:
                        d.setdefault("codaris_rows", {})[v] = [f"{r[0]}:{r[1]} {r[2] or ''} {r[3] or ''}".strip() for r in x["rows"]][:25]
            if a.get("callees") is not None:
                js = [judge_callees(truth, g, ix, q["source"], keep(x["rows"])) for q, x in zip(qs["callees"], a["callees"])]
                items[v]["callees"][repo] = js
                res["callees"] = prf(js)
                for d, j, x in zip(detail["callees"], js, a["callees"]):
                    d["tools"][v] = [j["tp"], j["fp"], j["fn"]]
                    if v == base:
                        d["codaris_rows"] = [f"{r[0]}:{r[1]} {r[2] or ''} {r[3] or ''}".strip() for r in x["rows"]][:25]
            if a.get("paths") is not None and only is None:
                js = [judge_path(g, ix, q, x["chain"]) for q, x in zip(qs["paths"], a["paths"])]
                items[v]["paths"][repo] = js
                res["paths"] = {k: sum(j[k] for j in js) for k in ("answered", "valid", "valid_dispatch")} | {"n": len(js), "broken": sum(bool(x.get("broken")) for x in a["paths"])}
                for d, j, x in zip(detail["paths"], js, a["paths"]):
                    d["tools"][v] = {"valid": j["valid"], "chain": x["chain"] and [f"{r[0]}:{r[1]} {r[2]}" for r in x["chain"]]}
            report["repos"][repo]["tools"][v] = res
            full[v] = res
        if dev:
            report["dev_detail"][repo] = detail
        else:
            save(ROOT / "sealed/systems_callgraph" / f"detail-{label}-{repo}.json", detail)
    report["pooled"] = {}
    groups = {s: [r for r in repos if REPOS[r][0] == s] for s in ("dev", "heldout")}
    for s in ("dev", "heldout"):
        for lang in ("rust", "go"):
            groups[f"{s}-{lang}"] = [r for r in groups[s] if REPOS[r][1] == lang]
    for name, rs in groups.items():
        if not rs:
            continue
        pool = {}
        flat = lambda v, k: [x for r in rs for x in items[v][k].get(r, [])]
        full_n = {k: sum(len(items["codegraph"][k].get(r, [])) or len(items[base][k].get(r, [])) for r in rs) for k in ("callers", "callees", "paths")}
        for v in variants:
            e = {}
            if c := flat(v, "callers"):
                e["callers"] = prf(c)
                for st in ("unique", "overloaded"):
                    e["callers_" + st] = prf([x for x in c if x["stratum"] == st])
            if c := flat(v, "callees"):
                e["callees"] = prf(c)
            if c := flat(v, "paths"):
                e["paths"] = {k: sum(j[k] for j in c) for k in ("answered", "valid", "valid_dispatch")} | {"n": len(c)}
            pool[v] = e
        cis = {}
        valid = lambda xs: sum(x["valid"] for x in xs) / len(xs)
        for kind, pick, stat in (("callers", lambda x: True, f1_of), ("callers_unique", lambda x: x["stratum"] == "unique", f1_of),
                                 ("callers_overloaded", lambda x: x["stratum"] == "overloaded", f1_of), ("callees", lambda x: True, f1_of), ("paths", lambda x: True, valid)):
            k = kind.split("_")[0]
            get = lambda v: [x for x in flat(v, k) if pick(x)]
            n = sum(1 for x in get(max(RIVALS, key=lambda t: len(get(t)))))
            rivals = [t for t in RIVALS if n and len(get(t)) == n]
            if not rivals:
                continue
            best = max(rivals, key=lambda t: stat(get(t)))
            cis[kind] = {"best_rival": best, "best_value": round(stat(get(best)), 4)}
            for v in variants:
                if v.startswith("codaris") and len(get(v)) == n:
                    cis[kind][v] = paired_ci(get(v), get(best), stat)
        report["pooled"][name] = {"tools": pool, "vs_best_rival": cis}
    Path(out).parent.mkdir(parents=True, exist_ok=True)
    Path(out).write_text(json.dumps(report, separators=(",", ":")) + "\n")
    print_report(report)


def print_report(rep):
    f = lambda x: "  -  " if x is None else f"{x:.3f}"
    blocks = [(r, d["tools"], None) for r, d in rep["repos"].items()] + [("POOLED " + k, d["tools"], d["vs_best_rival"]) for k, d in rep["pooled"].items()]
    for title, tools, ci in blocks:
        print(f"\n## {title}\n{'tool':34} callers P/R/F1 (macroF1)      uniqF1 overF1 wrongOwner | callees P/R/F1      | paths valid/answered/n")
        for t, e in tools.items():
            c, u, o, k, p = (e.get(x) for x in ("callers", "callers_unique", "callers_overloaded", "callees", "paths"))
            a = f"{f(c['P'])} {f(c['R'])} {f(c['F1'])} ({f(c['macroF1'])})   {f(u['F1'])}  {f(o['F1'])} {c['wrong_owner']:5}/{c['fp']:<5}" if c else " " * 60
            b = f"{f(k['P'])} {f(k['R'])} {f(k['F1'])}" if k else " " * 17
            print(f"{t:34} {a} | {b} | " + (f"{p['valid']}({p['valid_dispatch']})/{p['answered']}/{p['n']}" if p else ""))
        for k, d in (ci or {}).items():
            print("  CI", k, json.dumps(d))


# --------------------------------------------------------------------------- adapter verification

def cmd_verify(repo, n=8):
    """Ask the rivals' public CLI/MCP the same caller questions and compare with the store-based answers."""
    truth = json.loads(truth_path(repo).read_text())
    defs, ix = truth["defs"], DefIndex(truth["defs"])
    qs = truth["questions"]["callers"]
    pick = qs[:: max(1, len(qs) // n)][:n]
    norm = lambda rows: {x for x in (ix.find(f, l, nm) for f, l, nm, *_ in rows) if x is not None}
    stored = {t: json.loads(answers_path(repo, t).read_text()) for t in ("codegraph", "cbm", "repowise", "graphify")}
    rw = Mcp([TOOLS / "repowise/bin/repowise", "mcp", "--all", "."], workcopy(repo, "repowise"), quiet_env())
    cb = Mcp([TOOLS / "cbm/bin/codebase-memory-mcp"], workcopy(repo, "cbm"), cbm_env(repo))
    tally = collections.defaultdict(collections.Counter)
    for q in pick:
        i, d = qs.index(q), defs[q["target"]]
        live = {}
        out = json.loads(run([NPM / "codegraph", "callers", d["name"], "-f", d["file"], "-l", "5000", "-j"], workcopy(repo, "codegraph"), quiet_env()) or "{}")
        live["codegraph"] = [(c["filePath"], c["startLine"], c["name"]) for x in out.get("definitions", [])
                             if d["start"] <= x["definition"]["startLine"] <= d["end"] for c in x["callers"] if "calls" in c["relationships"]]
        cy = (f"MATCH (a)-[:CALLS]->(b) WHERE b.file_path = '{d['file']}' AND b.name = '{d['name']}' AND b.start_line >= {d['start']} AND b.start_line <= {d['end']} "
              "RETURN a.file_path, a.start_line, a.name")
        res = json.loads(cb.call("query_graph", {"project": repo, "query": cy, "format": "json", "max_rows": 5000, "max_output_tokens": 1000000}))
        live["cbm"] = [(r[0], int(r[1] or 0), r[2]) for r in res.get("rows", [])]
        db = sqlite3.connect(workcopy(repo, "repowise") / ".repowise/wiki.db")
        ids = [r[0] for r in db.execute("select node_id from graph_nodes where file_path=? and name=? and start_line between ? and ?", (d["file"], d["name"], d["start"], d["end"]))]
        live["repowise"] = []
        for sid in ids:
            res = json.loads(rw.call("get_context", {"targets": [sid], "include": ["callers"]}))
            for t in res.get("targets", {}).values():
                live["repowise"] += [(c["file"], c["line"], c["name"].split(".")[-1]) for c in t.get("callers") or [] if not c.get("via_wrapper") and c.get("edge_type") == "calls"]
        sel = f"{d['owner']}.{d['name']}" if d["owner"] else f"{d['file']}:{d['name']}"
        r = subprocess.run([TOOLS / "graphify/bin/graphify", "callers", sel], cwd=workcopy(repo, "graphify"), env=quiet_env(), capture_output=True, text=True)
        txt = r.stdout.split("rg found")[0]
        live["graphify"] = None if "ambiguous" in txt or r.returncode else [(m[0], int(m[1]), None) for m in re.findall(r"^(\S+?):(\d+)  ", txt, re.M)]
        for t, rows in live.items():
            if rows is None:
                tally[t]["cli_ambiguous_or_error"] += 1
                continue
            a, b = norm(rows), norm(stored[t]["callers"][i]["rows"])
            tally[t]["same" if a == b else "live_subset" if a < b else "live_superset" if a > b else "differ"] += 1
            tally[t]["nonempty"] += bool(b)
            if a != b and REPOS[repo][0] == "dev":
                print("  DIFF", t, f"{d['file']}:{d['line']}", d["name"], "live-only", [defs[x]["name"] for x in a - b][:4], "store-only", [defs[x]["name"] for x in b - a][:4])
    for m in (rw, cb):
        m.__exit__()
    print(repo, {k: dict(v) for k, v in tally.items()})


def main():
    global ROOT, STATE, TOOLS, NPM
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("step", choices=["truth", "rivals", "codaris", "score", "verify"])
    ap.add_argument("--root", default=os.environ.get("BENCH_ROOT", "."))
    ap.add_argument("--repos", default=",".join(REPOS))
    ap.add_argument("--tools", default=",".join(RIVALS))
    ap.add_argument("--codaris", help="codaris executable")
    ap.add_argument("--label", default="v0.4.0")
    ap.add_argument("--out")
    a = ap.parse_args()
    ROOT = Path(a.root).resolve()
    STATE, TOOLS = ROOT / "state/systems_callgraph", ROOT / "tools"
    NPM = TOOLS / "npm/node_modules/.bin"
    repos = a.repos.split(",")
    if a.step == "score":
        out = a.out or Path(__file__).resolve().parents[1] / "results/20261229-linux-independent" / f"systems_callgraph-{a.label}.json"
        return cmd_score(a.label, out, repos)
    for r in repos:
        if a.step == "truth":
            t = build_truth(r)
            save(truth_path(r), t)
            print(r, json.dumps(t["health"]), {k: len(v) for k, v in t["questions"].items()}, flush=True)
        elif a.step == "rivals":
            cmd_rivals(r, a.tools.split(","))
        elif a.step == "verify":
            cmd_verify(r)
        else:
            cmd_codaris(r, Path(a.codaris).resolve(), a.label)


if __name__ == "__main__":
    main()
