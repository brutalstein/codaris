#!/usr/bin/env python3
"""File localization from real git history: Codaris against installed rivals (Linux).

Question: given only a commit message, which existing source files did the commit change?
Ground truth is the commit's own diff. Nothing here is written or picked by hand.

Leak control. Per repository, commits are walked newest to oldest until --per-repo
eligible ones are found. One snapshot is exported with `git archive` at the parent of
the oldest mined commit, so the tree holds none of the mined changes. Every tool gets
its own copy with a fresh one-commit `git init`: no tool can see any later (or earlier)
history. Commits whose changed files are not all present in that snapshot are dropped.
Commits whose subject names a changed file or path (tests included) are dropped; a body
that does so removes only the subject+body question.

Phases (each cached under the state directory):
  mine -> snapshot -> answers per (repository, tool) -> score
Rivals' answers are kept, so a new Codaris build needs only
  --codaris PATH --label NAME --tools codaris_context,codaris_rank

Held-out questions and answers go only to --sealed; the result file has aggregates for
them and nothing per question.

BENCH_ROOT (or --root) must hold: repos/ heldout/ tools/ state/ sealed/ (cpu.lock and cpu.gate are created).
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import random
import re
import select
import shutil
import statistics
import subprocess
import sys
import tarfile
import time

DEV = ["requests", "ripgrep", "hono", "zod", "xstate", "fastapi", "bat", "mux", "urfavecli"]
HELDOUT = ["click", "httpx", "zustand", "pinia", "clap", "fd", "cobra", "gin", "gson"]
SOURCE_EXTS = {".py", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".rs", ".go", ".java"}
NON_SOURCE_DIRS = {
    "test", "tests", "__tests__", "testing", "testdata", "spec", "specs", "bench", "benches", "benchmark",
    "benchmarks", "example", "examples", "_examples", "docs", "docs_src", "doc", "site", "website", "scripts",
    "fixture", "fixtures", "__fixtures__", "__mocks__", "e2e", "snapshots", "__snapshots__", "playground",
    "vendor", "node_modules", "dist",
}
KEYS = ["hit@1", "hit@5", "hit@10", "mrr@10", "ndcg@10", "recall@10"]
SEED = 20261229
MAX_BODY_QUERY = 480

STOPWORDS = frozenset(
    "a an the and or but if then else when where while for from to of in on at by with without as is are was were "
    "be been being have has had do does did will would should could can may might must not no nor so than too very "
    "just only also this that these those it its they them their we our you your all any both each more most other "
    "some such into over after before between through during under again further once here there why how what which "
    "who whom up down out off about above below".split())


# ---------------------------------------------------------------- mining

def is_source(path: str) -> bool:
    parts = path.lower().split("/")
    name = parts[-1]
    if Path(name).suffix not in SOURCE_EXTS or any(p in NON_SOURCE_DIRS for p in parts[:-1]):
        return False
    stem = name.rsplit(".", 1)[0]
    if re.search(r"(^test_|_tests?$|\.(test|spec|bench|test-d|config|conf)$)", stem) or name.endswith(".d.ts"):
        return False
    return stem not in {"conftest", "tests", "test", "setup", "noxfile"}


BOT = re.compile(r"\[bot\]|dependabot|renovate|greenkeeper|pre-commit|github-actions|snyk|release-please|changesets", re.I)
SKIP = re.compile(
    r"^(merge\b|release\b|prepare\b.*\brelease|cut\b.*\brelease|version packages|changeset|publish\b)"
    r"|^\w+\((deps|deps-dev|release|dep)[^)]*\)"
    r"|^(chore|build|ci)[:!].*\b(release|deps|dependenc)"
    r"|\b(bump|upgrade|update|pin|unpin)\b.*(\bdeps?\b|\bdependenc|\bversion\b|\bto v?\d|\bv?\d+\.\d+|lock ?file)"
    r"|\bbump(ed|s)?\b"
    r"|^\W*(release\b.*)?[\w./@-]*?[ @-]?v?\d+\.\d+(\.\d+)?([-.]?(a|b|rc|alpha|beta|pre|dev)[-.]?\d*)?\W*$"
    r"|\brelease (version|v?\d)|\bversion \d+\.\d+",
    re.I)
EMOJI = re.compile(r"^(?:[^\w\s`'\"(\[<@$#*./\\-]|:[a-z_]+:|\s)+")
PREFIX = re.compile(r"^(?:\[[^\]]{1,40}\]|[\w@./*+-]+(?:,\s?[\w./*+-]+)*(?:\([^)]*\))?!?:)\s+")
PR = re.compile(r"\s*\((?:(?:fix(?:es)?|closes?|resolves?|pr)\s+)?(?:GH-|#)\d+(?:,?\s*(?:GH-|#)\d+)*\)"
                r"|\s*(?:\b(?:fix(?:es)?|closes?|resolves?|pr)\s+)?(?:\bGH-|#)\d+(?=\W*$)", re.I)
TRAILER = re.compile(
    r"^\s*(co-authored-by|signed-off-by|reviewed-by|acked-by|helped-by|tested-by|reported-by|change-id|"
    r"(close[sd]?|fix(e[sd])?|resolve[sd]?|refs?|ref|see|pr)\b:?\s*(#|gh-|http)|\(?cherry picked from|git-svn-id).*$",
    re.I | re.M)


def git(repo: Path, *args: str) -> str:
    env = dict(os.environ, GIT_OPTIONAL_LOCKS="0")
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, encoding="utf-8",
                          errors="replace", check=True, env=env).stdout


def clean_subject(subject: str) -> str:
    s = EMOJI.sub("", subject).strip()
    s = PREFIX.sub("", s, count=1)
    s = EMOJI.sub("", s).strip()
    while True:
        t = PR.sub("", s).strip()
        if t == s:
            break
        s = t
    return re.sub(r"\(\s*\)", "", re.sub(r"\s+", " ", s)).strip()


def clean_body(body: str) -> str:
    b = re.sub(r"<!--.*?-->", " ", body, flags=re.S)
    b = re.sub(r"https?://\S+", " ", PR.sub("", TRAILER.sub("", b)))
    b = re.sub(r"^\s*(```.*|-{3,}|={3,})\s*$", " ", b, flags=re.M)
    return re.sub(r"\s+", " ", b).strip()


def leaks(query: str, changed: list[str]) -> bool:
    q = query.lower()
    for p in changed:
        p = p.lower()
        no_ext = p.rsplit(".", 1)[0] if "." in p.rsplit("/", 1)[-1] else p
        name = p.rsplit("/", 1)[-1]
        tails = {p, name, no_ext} if "/" in no_ext else {p, name}
        pieces = no_ext.split("/")
        tails |= {"/".join(pieces[i:]) for i in range(1, len(pieces) - 1)}  # partial paths such as middleware/jwt
        for t in tails:
            if len(t) >= 3 and re.search(r"(?<![\w])" + re.escape(t) + r"(?![\w])", q):
                return True
    return False


def mine(name: str, repo: Path, want: int) -> dict:
    log = git(repo, "log", "--date-order", "--no-merges", "--no-renames", "--name-status",
              "--format=%x1e%H%x1f%P%x1f%an <%ae>%x1f%s%x1f%b%x1f%cI%x1f")
    cands, seen, funnel = [], set(), Counter()
    for rec in log.split("\x1e")[1:]:
        sha, parent, author, subject, body, date, files = rec.split("\x1f")
        funnel["non_merge_commits"] += 1
        status = [l.split("\t", 1) for l in files.strip().splitlines() if "\t" in l]
        src = [(s, p) for s, p in status if is_source(p)]
        mod = [p for s, p in src if s == "M"]
        if not parent or not 1 <= len(mod) <= 5 or any(s not in "MA" for s, _ in src):
            continue
        funnel["changes_1_to_5_source"] += 1
        if BOT.search(author) or SKIP.search(EMOJI.sub("", subject).strip()) or SKIP.search(clean_subject(subject)):
            continue
        funnel["not_bot_release_dependency"] += 1
        q = clean_subject(subject)
        if len(q) < 12 or len(re.findall(r"[A-Za-z]{3,}", q)) < 2 or q.lower() in seen:
            continue
        funnel["usable_subject"] += 1
        changed = [p for _, p in status]
        if leaks(q, changed):
            continue
        funnel["subject_names_no_changed_file"] += 1
        seen.add(q.lower())
        b = clean_body(body)
        full = None
        if len(b) >= 30:
            full = f"{q}. {b}"
            if len(full) > MAX_BODY_QUERY:
                full = full[:MAX_BODY_QUERY].rsplit(" ", 1)[0]
            if leaks(full, changed):
                full = None
        stems = {Path(p).stem.lower() for p in mod}
        words = set(re.findall(r"[a-z0-9_-]+", q.lower()))
        cands.append({"id": f"{name}:{sha[:10]}", "repo": name, "sha": sha, "date": date, "subject_query": q,
                      "body_query": full, "truth": sorted(mod), "stem_in_subject": bool(stems & words)})
    best = None
    for k in range(min(want, len(cands)), len(cands) + 1):
        snap = git(repo, "rev-parse", cands[k - 1]["sha"] + "^").strip() if k else ""
        have = set(git(repo, "ls-tree", "-r", "--name-only", "-z", snap).split("\0"))
        kept = [c for c in cands[:k] if all(p in have for p in c["truth"])]
        if best is None or len(kept) > len(best[1]):
            best = (snap, kept, k)
        if len(kept) >= want:
            break
    if best is None:
        raise SystemExit(f"{name}: no eligible commits")
    snap, kept, k = best
    for c in kept:  # proof that the snapshot holds none of the mined commits
        if subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", c["sha"], snap]).returncode != 1:
            raise SystemExit(f"{name}: snapshot contains a mined commit")
    funnel["candidates_walked"], funnel["kept"] = k, len(kept)
    ages = [c["date"] for c in kept]
    return {"repo": name, "head": git(repo, "rev-parse", "HEAD").strip(), "snapshot": snap,
            "snapshot_date": git(repo, "log", "-1", "--format=%cI", snap).strip(),
            "newest_commit": max(ages), "oldest_commit": min(ages), "funnel": dict(funnel), "tasks": kept}


def tree_for(ctx, repo: str, tool: str, snap: str) -> Path:
    """A private copy of the snapshot per tool, so tools never see each other's files."""
    dst = ctx.state / "trees" / repo / f"{tool}-{snap[:10]}"
    if (dst / ".git").is_dir() and dst.with_suffix(".ok").exists():
        return dst
    shutil.rmtree(dst, ignore_errors=True)
    dst.mkdir(parents=True)
    tar = dst.with_suffix(".tar")
    with open(tar, "wb") as f:
        subprocess.run(["git", "-C", str(ctx.src[repo]), "archive", snap], stdout=f, check=True)
    with tarfile.open(tar) as t:
        t.extractall(dst, filter="data")
    tar.unlink()
    env = dict(os.environ, HOME=str(ctx.state), GIT_CONFIG_GLOBAL="/dev/null")
    for a in (["init", "-q"], ["add", "-A", "-f"],
              ["-c", "user.name=bench", "-c", "user.email=bench@example.invalid", "commit", "-qm", "snapshot"]):
        subprocess.run(["git", "-C", str(dst), *a], check=True, env=env, capture_output=True)
    dst.with_suffix(".ok").touch()
    return dst


# ---------------------------------------------------------------- tool plumbing

class Mcp:
    def __init__(self, cmd, cwd, env, log):
        self.err = open(log, "ab")
        self.p = subprocess.Popen(cmd, cwd=str(cwd), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err)
        self.buf, self.n = b"", 0
        r = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": "bench", "version": "1"}}, 120)
        if "result" not in r:
            raise RuntimeError(f"initialize failed: {str(r)[:300]}")
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, o):
        self.p.stdin.write((json.dumps(o) + "\n").encode())
        self.p.stdin.flush()

    def request(self, method, params, timeout):
        self.n += 1
        self._send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        end = time.monotonic() + timeout
        while True:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                try:
                    m = json.loads(line)
                except ValueError:
                    continue
                if m.get("id") == self.n and ("result" in m or "error" in m):
                    return m
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.p.stdout], [], [], left)[0]:
                raise TimeoutError(f"{method} timed out after {timeout}s")
            chunk = os.read(self.p.stdout.fileno(), 1 << 16)
            if not chunk:
                raise RuntimeError(f"server exited with {self.p.poll()}")
            self.buf += chunk

    def call(self, name, args, timeout=120):
        t = time.perf_counter()
        m = self.request("tools/call", {"name": name, "arguments": args}, timeout)
        ms = (time.perf_counter() - t) * 1000
        if "error" in m:
            raise RuntimeError(str(m["error"])[:300])
        text = "\n".join(c.get("text", "") for c in m["result"].get("content", []))
        if m["result"].get("isError"):
            raise RuntimeError(text[:300])
        return text, ms

    def close(self):
        try:
            self.p.stdin.close()
            self.p.wait(20)
        except Exception:
            self.p.kill()
            self.p.wait()
        self.err.close()


def uniq(paths, tree: Path):
    out, prefix = [], str(tree) + "/"
    for p in paths:
        if not p:
            continue
        p = p.replace("\\", "/")
        p = p[len(prefix):] if p.startswith(prefix) else p
        p = p[2:] if p.startswith("./") else p
        if p not in out:
            out.append(p)
    files = [p for p in out if (tree / p).is_file()]  # folders and modules are not file answers
    if out and not files:
        raise RuntimeError(f"none of {len(out)} returned paths is a file, e.g. {out[0]}")
    return files


def home_env(home: Path, **extra) -> dict:
    env = {k: v for k, v in os.environ.items() if not re.search(r"API_KEY|TOKEN|SECRET|ANTHROPIC|OPENAI|CLAUDE", k)}
    for var, sub in (("HOME", ""), ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("XDG_CONFIG_HOME", "config"),
                     ("XDG_STATE_HOME", "st")):
        d = home / sub
        d.mkdir(parents=True, exist_ok=True)
        env[var] = str(d)
    env.update(DO_NOT_TRACK="1", CODEGRAPH_TELEMETRY="0", NO_COLOR="1", **extra)
    return env


def ask(queries, fn):
    """Run fn over the queries; an exception is recorded as an error, never as an empty answer."""
    rows = []
    for q in queries:
        try:
            files, ms, note = fn(q)
            rows.append({"files": files[:50], "ms": round(ms, 2), **({"note": note} if note else {})})
        except Exception as e:  # noqa: BLE001 - every tool failure must be kept with its reason
            rows.append({"files": [], "ms": None, "error": f"{type(e).__name__}: {e}"[:300]})
            if isinstance(e, (TimeoutError, BrokenPipeError)) or "server exited" in str(e):
                rows += [{"files": [], "ms": None, "error": "server lost earlier"}] * (len(queries) - len(rows))
                break
    return rows


def sh(cmd, cwd, env, timeout=900, stdin=None):
    r = subprocess.run([str(c) for c in cmd], cwd=str(cwd), env=env, capture_output=True, text=True, encoding="utf-8",
                       errors="replace", timeout=timeout, input=stdin if stdin is not None else "")
    if r.returncode:
        raise RuntimeError(f"{Path(str(cmd[0])).name} exit {r.returncode}: {(r.stderr or r.stdout)[-300:]}")
    return r.stdout


# ---------------------------------------------------------------- adapters: (ctx, repo, tree, queries) -> (index_s, rows)

def codaris(kind):
    def run(ctx, repo, tree, queries):
        home = ctx.state / "home" / f"codaris-{ctx.label}-{kind}" / repo
        shutil.rmtree(home, ignore_errors=True)
        env = home_env(home)
        t = time.perf_counter()
        sh([ctx.codaris, "index"], tree, env)
        index_s = time.perf_counter() - t
        m = Mcp([str(ctx.codaris), "mcp"], tree, env, home / "stderr.log")

        def rank(q):
            text, ms = m.call("codaris_rank", {"query": q[:500], "limit": 32})
            return uniq([h["path"] for h in json.loads(text)["hits"]], tree), ms, None

        def context(q):
            text, ms = m.call("codaris_context", {"task": q, "budget_tokens": 8000, "format": "json"})
            j = json.loads(text)  # `ranked` is the tool's own file order; evidence and suspects only extend it
            return uniq(j["ranked"] + [e.get("path") for e in j["evidence"]]
                        + [s.get("path") for s in j.get("suspects") or [] if isinstance(s, dict)], tree), ms, None

        fn = rank if kind == "rank" else context
        try:
            fn("warm up")
            return index_s, ask(queries, fn)
        finally:
            m.close()
    return run


SEMBLE_CHILD = r"""
import json, sys, time
from semble import SembleIndex
repo, model = sys.argv[1], sys.argv[2] or None
queries = json.load(sys.stdin)
t = time.perf_counter(); index = SembleIndex.from_path(repo, model_path=model); index_s = time.perf_counter() - t
index.search("warm up", top_k=10)
rows = []
for q in queries:
    t = time.perf_counter(); res = index.search(q, top_k=100); ms = (time.perf_counter() - t) * 1000
    rows.append({"files": [r.chunk.file_path for r in res], "ms": ms})
print("\n@@" + json.dumps({"index_s": index_s, "rows": rows}))
"""


class Unavailable(Exception):
    pass


def semble(ctx, repo, tree, queries):
    home = ctx.state / "home" / "semble" / repo
    env = home_env(home, SEMBLE_CACHE_LOCATION=str(home / "index"))
    if ctx.semble_home:
        env["HF_HOME"] = str(ctx.semble_home)
    if ctx.semble_sparse_model:
        env["SEMBLE_SPARSE_MODEL_NAME"] = str(ctx.semble_sparse_model)
    if not ctx.semble_online:
        env.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    try:
        out = sh([ctx.semble_python, "-c", SEMBLE_CHILD, tree, ctx.semble_model or ""], home, env, stdin=json.dumps(queries))
    except RuntimeError as e:
        if re.search(r"offline|LocalEntryNotFound|huggingface|cached files|ConnectError|Max retries", str(e), re.I):
            raise Unavailable("embedding model not present locally and its host is not reachable") from e
        raise
    j = json.loads(out.rsplit("@@", 1)[1])
    return j["index_s"], [{"files": uniq(r["files"], tree)[:50], "ms": round(r["ms"], 2)} for r in j["rows"]]


def codegraph(kind):
    def run(ctx, repo, tree, queries):
        env = home_env(ctx.state / "home" / "codegraph" / f"{repo}-{kind}")
        exe = ctx.tools / "npm/node_modules/.bin/codegraph"
        shutil.rmtree(tree / ".codegraph", ignore_errors=True)
        t = time.perf_counter()
        sh([exe, "init", "--local-only", "-y", "."], tree, env)
        index_s = time.perf_counter() - t
        if kind == "explore":
            m = Mcp([str(exe), "serve", "--mcp"], tree, env, ctx.state / "home" / "codegraph" / f"{repo}.log")

            def fn(q):
                text, ms = m.call("codegraph_explore", {"query": q})
                # headings of the source section first, then the tool's own "Not shown above" list
                shown = re.findall(r"^\*\*`([^`\n]+)`\*\*", text, re.M)
                tail = text.split("**Not shown above", 1)
                more = re.findall(r"^- (\S+\.\w+): ", tail[1], re.M) if len(tail) == 2 else []
                files = uniq(shown + more, tree)
                return files, ms, None if files else "no files: " + text[:80].replace("\n", " ")
        else:
            m = None

            def fn(q):
                t = time.perf_counter()
                if kind == "query":
                    out = sh([exe, "query", "-l", "100", "-j", "--", q], tree, env, 120)
                    ms = (time.perf_counter() - t) * 1000
                    start = out.find("[")
                    if start < 0:
                        return [], ms, out.strip()[:80]
                    j = json.JSONDecoder().raw_decode(out[start:])[0]
                    return uniq([r["node"]["filePath"] for r in j], tree), ms, None
                out = sh([exe, "context", "-f", "json", "--no-code", "-n", "60", "--", q], tree, env, 120)
                ms = (time.perf_counter() - t) * 1000
                j = json.JSONDecoder().raw_decode(out[out.index("{"):])[0]
                return uniq([n["filePath"] for n in j["entryPoints"] + j["nodes"]] + j.get("relatedFiles", []), tree), ms, None
        try:
            return index_s, ask(queries, fn)
        finally:
            if m:
                m.close()
    return run


def cbm(kind):
    def run(ctx, repo, tree, queries):
        base = ctx.state / "cbm" / f"{repo}-{kind}"
        shutil.rmtree(base, ignore_errors=True)
        # its daemon socket lives in the runtime directory and must fit the 108-byte socket path limit
        sock = ctx.state / "s" / hashlib.sha256(f"{repo}{kind}".encode()).hexdigest()[:4]
        shutil.rmtree(sock, ignore_errors=True)
        (base / "cache").mkdir(parents=True)
        sock.mkdir(parents=True)
        env = home_env(base / "home", CBM_CACHE_DIR=str(base / "cache"), CBM_RUNTIME_DIR=str(sock))
        # its launcher keeps the pinned binary under ~/.cache: point there so that it is not downloaded again
        env["HOME"], env["XDG_CACHE_HOME"] = str(ctx.tools / "cbmhome"), str(ctx.tools / "cbmhome/.cache")
        m = Mcp([str(ctx.tools / "cbm/bin/codebase-memory-mcp")], tree, env, base / "stderr.log")
        try:
            t = time.perf_counter()
            text, _ = m.call("index_repository", {"repo_path": str(tree), "mode": "full"}, 900)
            index_s = time.perf_counter() - t
            project = json.loads(text)["project"]
            common = {"project": project, "format": "json", "max_output_tokens": 200000}

            def files_of(block):
                i = block["cols"].index("file")
                return uniq([r[i] for r in block["rows"]], tree)

            def bm25(q):
                text, ms = m.call("search_graph", {**common, "query": q, "limit": 200})
                files, note = files_of(json.loads(text)), None
                if not files:  # punctuation or AND/OR/NOT can break its full-text syntax: one cleaned retry
                    clean = " ".join(w.lower() for w in re.findall(r"\w+", q))
                    text, ms2 = m.call("search_graph", {**common, "query": clean, "limit": 200})
                    files, ms, note = files_of(json.loads(text)), ms + ms2, "retried with plain words"
                return files, ms, note

            def semantic(q):
                kw = list(dict.fromkeys(w for w in re.findall(r"\w+", q) if len(w) > 1 and w.lower() not in STOPWORDS))
                text, ms = m.call("search_graph", {**common, "semantic_query": kw, "semantic_limit": 200})
                return files_of(json.loads(text)["semantic"]), ms, None

            return index_s, ask(queries, bm25 if kind == "search_graph" else semantic)
        finally:
            m.close()
    return run


def repowise(kind):
    def run(ctx, repo, tree, queries):
        exe = ctx.tools / "repowise/bin/repowise"
        env = home_env(ctx.state / "home" / "repowise" / f"{repo}-{kind}", REPOWISE_SKIP_EDITOR_SETUP="1")
        sh([exe, "telemetry", "disable"], tree, env)
        t = time.perf_counter()
        if not (tree / ".repowise").is_dir() or not (tree / ".repowise/.bench-ok").exists():
            sh([exe, "init", "--no-prose", "--no-editor-setup", "--no-hook", "--no-distill-hook", "--no-claude-md",
                "--no-agents", "--embedder", "mock", "-y", "."], tree, env, 1800)
            (tree / ".repowise/.bench-ok").write_text(str(time.perf_counter() - t))
        index_s = float((tree / ".repowise/.bench-ok").read_text())
        m = Mcp([str(exe), "mcp", "--tools", "standard"], tree, env, ctx.state / "home" / "repowise" / f"{repo}.log")

        def fn(q):
            text, ms = m.call("search_codebase", {"query": q, "limit": 20,
                                                  **({"kind": "implementation"} if kind == "impl" else {})})
            j = json.loads(text)
            if "results" not in j:
                raise RuntimeError(text[:200])
            # `candidates` is documented as "distinct files to Read, best first" and wins when present
            return uniq([c.get("path") for part in ("candidates", "results", "lines") for c in j.get(part) or []], tree), ms, None
        try:
            fn("warm up")
            return index_s, ask(queries, fn)
        finally:
            m.close()
    return run


def tokens(text: str) -> list[str]:
    """Whole identifiers plus their camelCase / snake_case parts, repeats kept."""
    out = []
    for w in re.findall(r"[A-Za-z_$][\w$]*|\d+", text):
        parts = re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", w)
        whole = w.strip("_$").lower()
        out += [p.lower() for p in parts]
        if len(parts) > 1:
            out.append(whole)
    return [t for t in out if len(t) > 1 and t not in STOPWORDS]


def code_files(tree: Path) -> list[str]:
    return sorted(p for p in git(tree, "ls-files", "-z").split("\0") if p and Path(p).suffix.lower() in SOURCE_EXTS
                  and (tree / p).is_file() and (tree / p).stat().st_size < 1_000_000)


def bm25_rank(docs: dict[str, Counter], k1=1.2, b=0.75):
    n = max(1, len(docs))
    length = {p: sum(c.values()) for p, c in docs.items()}
    avg = sum(length.values()) / n or 1
    post = defaultdict(list)
    for p, c in docs.items():
        for t, f in c.items():
            post[t].append((p, f))

    def fn(q):
        t0 = time.perf_counter()
        score = defaultdict(float)
        for t, qf in Counter(tokens(q)).items():
            hits = post.get(t, [])
            idf = math.log(1 + (n - len(hits) + 0.5) / (len(hits) + 0.5))
            for p, f in hits:
                score[p] += qf * idf * f * (k1 + 1) / (f + k1 * (1 - b + b * length[p] / avg))
        return sorted(score, key=lambda p: (-score[p], p)), (time.perf_counter() - t0) * 1000, None
    return fn


def bm25_files(ctx, repo, tree, queries):
    t = time.perf_counter()
    docs = {p: Counter(tokens(p) + tokens((tree / p).read_text("utf-8", "replace"))) for p in code_files(tree)}
    fn = bm25_rank(docs)
    return time.perf_counter() - t, ask(queries, fn)


def ctags_symbols(ctx, repo, tree, queries):
    t = time.perf_counter()
    files = code_files(tree)
    out = sh(["ctags", "--output-format=json", "--fields=+S", "-f", "-", "-L", "-"], tree, dict(os.environ), stdin="\n".join(files))
    docs = {p: Counter(tokens(p)) for p in files}
    for line in out.splitlines():
        if line.startswith("{"):
            tag = json.loads(line)
            if tag.get("path") in docs:
                docs[tag["path"]].update(tokens(tag["name"]))
    fn = bm25_rank(docs)
    return time.perf_counter() - t, ask(queries, fn)


def rg_counts(ctx, repo, tree, queries):
    globs = [x for e in sorted(SOURCE_EXTS) for x in ("-g", "*" + e)]

    def fn(q):
        t0 = time.perf_counter()
        distinct, total = Counter(), Counter()
        for w in dict.fromkeys(w.lower() for w in re.findall(r"\w+", q) if len(w) > 2 and w.lower() not in STOPWORDS):
            r = subprocess.run(["rg", "--no-config", "--count-matches", "-i", "-F", "--no-messages", *globs, "-e", w, "."],
                               cwd=tree, capture_output=True, text=True, stdin=subprocess.DEVNULL)
            if r.returncode > 1:
                raise RuntimeError(f"rg exit {r.returncode}")
            for line in r.stdout.splitlines():
                p, c = line.rsplit(":", 1)
                distinct[p] += 1
                total[p] += int(c)
        return uniq(sorted(distinct, key=lambda p: (-distinct[p], -total[p], p)), tree), (time.perf_counter() - t0) * 1000, None
    return 0.0, ask(queries, fn)


TOOLS = {
    "codaris_context": codaris("context"), "codaris_rank": codaris("rank"), "semble": semble,
    "codegraph_query": codegraph("query"), "codegraph_explore": codegraph("explore"), "codegraph_context": codegraph("context"),
    "cbm_search_graph": cbm("search_graph"), "cbm_semantic": cbm("semantic"),
    "repowise_search": repowise("search"), "repowise_search_impl": repowise("impl"),
    "bm25_files": bm25_files, "ctags_symbols": ctags_symbols, "rg_counts": rg_counts,
}
CODARIS = ("codaris_context", "codaris_rank")


# ---------------------------------------------------------------- scoring

def score(files: list[str], truth: list[str]) -> dict:
    t = set(truth)
    ranks = [i for i, p in enumerate(files[:10], 1) if p in t]
    first = ranks[0] if ranks else None
    ideal = sum(1 / math.log2(i + 1) for i in range(1, min(10, len(t)) + 1))
    return {"hit@1": float(first == 1), "hit@5": float(bool(first and first <= 5)), "hit@10": float(bool(first)),
            "mrr@10": 1 / first if first else 0.0, "ndcg@10": sum(1 / math.log2(i + 1) for i in ranks) / ideal,
            "recall@10": len(ranks) / len(t)}


def mean(rows):
    return {k: round(sum(r[k] for r in rows) / len(rows), 4) for k in KEYS} if rows else {}


def bootstrap(a, b, clusters, n=2000):
    """Paired difference a-b, resampling whole clusters (a commit with its one or two questions)."""
    groups = defaultdict(list)
    for x, y, c in zip(a, b, clusters):
        groups[c].append(x - y)
    g = [(sum(v), len(v)) for _, v in sorted(groups.items())]
    rng = random.Random(SEED)
    boots = []
    for _ in range(n):
        s = w = 0
        for _ in g:
            d = g[int(rng.random() * len(g))]
            s, w = s + d[0], w + d[1]
        boots.append(s / w)
    boots.sort()
    return {"diff": round(sum(s for s, _ in g) / sum(w for _, w in g), 4),
            "ci95": [round(boots[int(0.025 * n)], 4), round(boots[int(0.975 * n) - 1], 4)]}


def questions(task_set: dict) -> list[dict]:
    out = []
    for t in task_set["tasks"]:
        for kind in ("subject", "body"):
            if t[f"{kind}_query"]:
                out.append({"id": f"{t['id']}:{kind}", "commit": t["id"], "repo": t["repo"], "kind": kind,
                            "query": t[f"{kind}_query"], "truth": t["truth"], "stem": t["stem_in_subject"]})
    return out


class Ctx:
    pass


def dump(path: Path, obj, indent=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp%d" % os.getpid())
    tmp.write_text(json.dumps(obj, indent=indent, ensure_ascii=False))
    tmp.replace(path)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", default=os.environ.get("BENCH_ROOT"), required=not os.environ.get("BENCH_ROOT"))
    ap.add_argument("--codaris", required=True)
    ap.add_argument("--label", required=True)
    ap.add_argument("--name", default="retrieval")
    ap.add_argument("--tools", default="all", help="comma separated; tools left out are scored from cached answers")
    ap.add_argument("--repos", default="all")
    ap.add_argument("--per-repo", type=int, default=30)
    ap.add_argument("--force", action="store_true", help="ask again even where answers are cached")
    ap.add_argument("--score-only", action="store_true")
    ap.add_argument("--no-score", action="store_true")
    ap.add_argument("--latency", action="store_true", help="time 10 dev questions per repository with the machine locked")
    ap.add_argument("--semble-python")
    ap.add_argument("--semble-model", help="local model directory")
    ap.add_argument("--semble-sparse-model", help="local directory of its sparse model")
    ap.add_argument("--semble-home", help="HF_HOME with the model already in it")
    ap.add_argument("--semble-online", action="store_true")
    ap.add_argument("--out")
    a = ap.parse_args()

    ctx = Ctx()
    root = Path(a.root).resolve()
    ctx.state, ctx.tools, ctx.label = root / "state" / a.name, root / "tools", a.label
    ctx.codaris = Path(a.codaris).resolve()
    ctx.semble_python = a.semble_python or root / "tools/semble/bin/python"
    ctx.semble_model, ctx.semble_home, ctx.semble_online = a.semble_model, a.semble_home, a.semble_online
    ctx.semble_sparse_model = a.semble_sparse_model
    ctx.src = {**{r: root / "repos" / r for r in DEV}, **{r: root / "heldout" / r for r in HELDOUT}}
    sealed = root / "sealed" / a.name
    repos = DEV + HELDOUT if a.repos == "all" else DEV if a.repos == "dev" else HELDOUT if a.repos == "heldout" else a.repos.split(",")
    tools = list(TOOLS) if a.tools == "all" else a.tools.split(",")
    if set(tools) - set(TOOLS) or set(repos) - set(ctx.src):
        ap.error("unknown tool or repository")
    exe_sha = hashlib.sha256(ctx.codaris.read_bytes()).hexdigest()
    ctx.state.mkdir(parents=True, exist_ok=True)
    lock, gate = open(root / "cpu.lock", "a+"), open(root / "cpu.gate", "a+")

    def private(repo):
        return ctx.state if repo in DEV else sealed

    def load_tasks(repo):
        f = private(repo) / "questions" / f"{repo}.json"
        if not f.exists():
            dump(f, mine(repo, ctx.src[repo], a.per_repo), 1)
        return json.loads(f.read_text())

    def answers_path(repo, tool, kind="answers"):
        return private(repo) / kind / repo / f"{tool}{'@' + a.label if tool in CODARIS else ''}.json"

    def run(repo, tool, qs, tasks, kind):
        path = answers_path(repo, tool, kind)
        key = hashlib.sha256(json.dumps([tasks["snapshot"], [q["query"] for q in qs]]).encode()).hexdigest()[:16]
        if path.exists() and not a.force:
            old = json.loads(path.read_text())
            if old["key"] == key and old["status"] == "ok" and (tool not in CODARIS or old["exe"] == exe_sha):
                return
        tree = tree_for(ctx, repo, tool, tasks["snapshot"])
        rec = {"key": key, "tool": tool, "status": "ok", "exe": exe_sha if tool in CODARIS else None}
        # flock has no writer priority: everyone passes the gate first, and a timing run keeps it while it waits and runs
        fcntl.flock(gate, fcntl.LOCK_EX)
        if kind == "latency":
            fcntl.flock(lock, fcntl.LOCK_EX)
        else:
            fcntl.flock(gate, fcntl.LOCK_UN)
            fcntl.flock(lock, fcntl.LOCK_SH)
        t = time.perf_counter()
        try:
            rec["index_s"], rec["rows"] = TOOLS[tool](ctx, repo, tree, [q["query"] for q in qs])
            assert len(rec["rows"]) == len(qs)
        except Unavailable as e:
            rec.update(status="unavailable", reason=str(e))
        except Exception as e:  # noqa: BLE001 - recorded as a failed run
            rec.update(status="failed", reason=f"{type(e).__name__}: {e}"[:400])
        finally:
            fcntl.flock(lock, fcntl.LOCK_UN)
            fcntl.flock(gate, fcntl.LOCK_UN)
        dump(path, rec, 1)
        bad = sum("error" in r for r in rec.get("rows", []))
        empty = sum(not r["files"] and "error" not in r for r in rec.get("rows", []))
        print(f"{kind} {repo:10} {tool:21} {rec['status']:11} q={len(qs):3} errors={bad} empty={empty} "
              f"{time.perf_counter() - t:6.1f}s {rec.get('reason', '') if repo in DEV else ''}", flush=True)

    if not a.score_only:
        for repo in repos:
            tasks = load_tasks(repo)
            qs = questions(tasks)
            for tool in tools:
                if a.latency:
                    if repo in DEV:
                        run(repo, tool, qs[:10], tasks, "latency")
                else:
                    run(repo, tool, qs, tasks, "answers")
    if a.no_score or a.latency:
        return

    # ------------------------------------------------ report over everything cached
    result = {"benchmark": "file localization from git history", "label": a.label, "codaris_sha256": exe_sha,
              "seed": SEED, "bootstrap": "paired, 2000 resamples, clustered by commit",
              "scoring": "raw = files in the tool's own order; source_only = same after dropping tests, docs and non-source files",
              "sets": {}}
    for set_name, members in (("dev", DEV), ("heldout", HELDOUT)):
        corpus, qs, ans, status = {}, [], defaultdict(list), defaultdict(dict)
        for repo in members:
            tasks = load_tasks(repo)
            rq = questions(tasks)
            key = hashlib.sha256(json.dumps([tasks["snapshot"], [q["query"] for q in rq]]).encode()).hexdigest()[:16]
            corpus[repo] = {k: tasks[k] for k in ("head", "snapshot", "snapshot_date", "oldest_commit", "newest_commit", "funnel")}
            corpus[repo].update(commits=len(tasks["tasks"]), questions=len(rq),
                                with_body=sum(q["kind"] == "body" for q in rq))
            for tool in TOOLS:
                p = answers_path(repo, tool)
                rec = json.loads(p.read_text()) if p.exists() else {"status": "not run"}
                if rec["status"] == "ok" and (rec["key"] != key or tool in CODARIS and rec["exe"] != exe_sha):
                    rec = {"status": "stale answers"}
                rows = rec.get("rows")
                status[tool][repo] = {"status": rec["status"], **({"reason": rec["reason"]} if rec.get("reason") else {}),
                                      **({"index_s": round(rec["index_s"], 2), "errors": sum("error" in r for r in rows),
                                          "empty": sum(not r["files"] and "error" not in r for r in rows)} if rows else {})}
                ans[tool] += rows if rows else [None] * len(rq)
            qs += rq
        live = [t for t in TOOLS if qs and all(r is not None for r in ans[t])]
        res = {"corpus": corpus, "status": status, "scored_tools": live, "views": {}}
        for view in ("raw", "source_only"):
            table = {t: [score([p for p in r["files"] if view == "raw" or is_source(p)], q["truth"])
                         for r, q in zip(ans[t], qs)] for t in live}
            vres = {}
            subsets = {"all": lambda q: True, "subject": lambda q: q["kind"] == "subject", "body": lambda q: q["kind"] == "body",
                       "subject_without_file_stem": lambda q: q["kind"] == "subject" and not q["stem"]}
            for sub, keep in subsets.items():
                idx = [i for i, q in enumerate(qs) if keep(q)]
                pooled = {t: mean([table[t][i] for i in idx]) for t in live}
                block = {"n": len(idx), "pooled": pooled}
                if sub != "subject_without_file_stem":
                    block["per_repo"] = {r: {"n": sum(qs[i]["repo"] == r for i in idx),
                                             **{t: mean([table[t][i] for i in idx if qs[i]["repo"] == r]) for t in live}}
                                         for r in members}
                rivals = [t for t in live if t not in CODARIS]
                cl = [qs[i]["commit"] for i in idx]
                block["codaris_vs"] = {c: {t: {k: bootstrap([table[c][i][k] for i in idx], [table[t][i][k] for i in idx], cl)
                                               for k in KEYS} for t in rivals + [x for x in CODARIS if x in live and x != c]}
                                       for c in CODARIS if c in live}
                if rivals:
                    block["best_rival"] = {k: max(rivals, key=lambda t: pooled[t][k]) for k in KEYS}
                vres[sub] = block
            res["views"][view] = vres
        if set_name == "dev":
            res["detail"] = [{"id": q["id"], "query": q["query"], "truth": q["truth"], "stem_in_subject": q["stem"],
                              "top": {t: ans[t][i]["files"][:10 if t in CODARIS else 4] if "error" not in ans[t][i] else {"error": ans[t][i]["error"]}
                                      for t in live}} for i, q in enumerate(qs)]
        result["sets"][set_name] = res
    lat = defaultdict(list)
    for repo in DEV:
        for tool in TOOLS:
            p = answers_path(repo, tool, "latency")
            if p.exists():
                rec = json.loads(p.read_text())
                if rec["status"] == "ok" and (tool not in CODARIS or rec["exe"] == exe_sha):
                    lat[tool] += [r["ms"] for r in rec["rows"] if r["ms"] is not None]
    if lat:
        result["latency_ms_side_note"] = {t: {"n": len(v), "p50": round(statistics.median(v), 1),
                                              "p95": round(sorted(v)[int(0.95 * (len(v) - 1))], 1)} for t, v in lat.items()}
    out = Path(a.out) if a.out else (Path(__file__).resolve().parents[1] / "results" / "20261229-linux-independent"
                                     / f"{a.name}-{a.label}.json")
    text = json.dumps(result, ensure_ascii=False, separators=(",", ":")).replace(str(root), "$BENCH_ROOT")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(text)
    print(f"wrote {out} ({len(text) / 1e6:.2f} MB)")
    for set_name, res in result["sets"].items():
        for sub in ("subject", "body", "all"):
            b = res["views"]["raw"][sub]
            print(f"\n{set_name} / {sub} n={b['n']}\n{'':22}" + "".join(f"{k:>10}" for k in KEYS))
            for t in sorted(res["scored_tools"], key=lambda t: -b["pooled"][t]["mrr@10"]):
                print(f"{t:22}" + "".join(f"{b['pooled'][t][k]:10.3f}" for k in KEYS))


if __name__ == "__main__":
    main()
