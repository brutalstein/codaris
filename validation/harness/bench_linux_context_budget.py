"""Independent Linux benchmark: context quality under a token budget, and freshness after live edits.

Part 1 (`budget`): 15 bug-fix/feature commits per repository. Question = commit message (<= 480
characters, names of changed files removed). The tools search a snapshot that is older than all the
mined commits. Truth = the changed pre-image lines of the commit, carried from the commit's parent
to the snapshot through unchanged lines only; a commit with one hunk that cannot be carried exactly
is dropped. Every answer is cut at the same budget by the same token counter.

Part 2 (`stale`): ten seeded edits per repository on a private copy, asked at once, polled until the
answer is right (arm `auto`), and asked again after the tool's own sync command (arm `sync`).

Paths come from arguments or BENCH_ROOT; nothing is written into the corpora.
  python3 bench_linux_context_budget.py run --root ROOT --codaris BIN --label NAME --out FILE.json
Questions and the answers of rivals are cached, so a second call with another binary and label only
runs that binary. `--tools semble` adds semble once its two models can be loaded: name local copies in
SEMBLE_MODEL_NAME and SEMBLE_SPARSE_MODEL_NAME, or set HF_HUB_OFFLINE=0 where the model host is allowed.
Held-out questions and answers are only written under ROOT/sealed/context_budget.
"""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import math
import os
import random
import re
import select
import shutil
import signal
import statistics
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

NAME = "context_budget"
VERSION = 1
STALE_VERSION = 3
SEED = 20261229
BUDGETS = (500, 1000, 2000, 4000)
PER_REPO = 15
DEV = ("requests", "ripgrep", "hono", "zod", "fastapi", "mux")
HELD = ("click", "httpx", "pinia", "clap", "cobra", "gin")
STALE_DEV = ("requests", "zod", "mux")
STALE_HELD = ("httpx", "zustand", "gin")
CODE_EXT = (".py", ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".go", ".vue")
RIVALS = ("codegraph_context", "codegraph_explore", "cbm", "semble", "ctl_file_heads", "ctl_line_windows")
STALE_RIVALS = ("codegraph", "cbm", "graphify", "repowise", "semble")
HEAL_LIMIT = 30.0
ADAPTER = {"cbm": ":2"}  # raised when one adapter changes, so only its cached answers are redone


# ------------------------------------------------------------------ token counter
# tiktoken's vocabulary cannot be downloaded here. The counter follows the o200k_base pre-tokenizer
# and charges long words and punctuation runs extra; its two constants and the scale were fitted on
# 67 corpus files against a bundled o200k_base table (mean ratio 1.00, sd 0.067; bytes/4: sd 0.166).
PIECE = re.compile(
    r"'(?:[sdmt]|ll|ve|re)\b|[^\S\r\n]?[A-Za-z]+|\d{1,3}|[^\S\r\n]?[^\s\w]+[\r\n]*|\s*[\r\n]+"
    r"|[^\S\r\n]+(?=[^\S\r\n])|[^\S\r\n]+|\w", re.A)
SUBWORD = re.compile(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+")
TOKEN_SCALE = 1 / 1.056


def piece_cost(piece: str) -> int:
    core = piece.strip()
    if core and core[0].isascii() and core[0].isalpha():
        return sum((len(w) + 13) // 14 for w in SUBWORD.findall(core))
    if core and core[0] != "'" and not core[0].isalnum():
        return (len(core) + 4) // 5
    return 1


def tokens(text: str) -> int:
    return math.ceil(sum(piece_cost(m.group()) for m in PIECE.finditer(text)) * TOKEN_SCALE)


def cut(text: str, budget: int) -> str:
    """Longest prefix that ends at a piece boundary and costs at most `budget`."""
    limit, used = budget / TOKEN_SCALE, 0
    for m in PIECE.finditer(text):
        used += piece_cost(m.group())
        if used > limit:
            return text[:m.start()]
    return text


# ------------------------------------------------------------------ small helpers
def sh(cmd, cwd=None, env=None, timeout=600, check=True, stdin=None):
    r = subprocess.run([str(c) for c in cmd], cwd=cwd, env=env, timeout=timeout, input=stdin,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if check and r.returncode:
        raise RuntimeError(f"{cmd[:4]} rc={r.returncode}: {r.stderr.decode(errors='replace')[-400:]}")
    return r


def git(repo, *args, check=True, env=None):
    return sh(["git", "-C", repo, *args], check=check, env=env).stdout.decode("utf-8", "replace")


def load(path: Path, default=None):
    return json.loads(path.read_text()) if path.exists() else default


def store(path: Path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False))
    tmp.replace(path)


@contextlib.contextmanager
def cpu_lock(root: Path, exclusive=False):
    """Shared for accuracy, exclusive for delays. Everyone passes the gate first, because flock does not
    favour writers: a timing run keeps the gate closed while it waits for and holds the lock."""
    with open(root / "cpu.gate", "a") as gate, open(root / "cpu.lock", "a") as fh:
        fcntl.flock(gate, fcntl.LOCK_EX)
        if not exclusive:
            fcntl.flock(gate, fcntl.LOCK_UN)
        fcntl.flock(fh, fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH)
        try:
            yield
        finally:
            fcntl.flock(fh, fcntl.LOCK_UN)
            fcntl.flock(gate, fcntl.LOCK_UN)


class Ctx:
    """Directories and binaries."""

    def __init__(self, a):
        self.root = Path(a.root).resolve()
        self.work = self.root / "state" / NAME
        self.codaris = Path(a.codaris).resolve() if a.codaris else None
        self.label = a.label
        self.repos = [r for r in (getattr(a, "repos", "") or "").split(",") if r]
        t = self.root / "tools"
        self.codegraph = t / "npm/node_modules/.bin/codegraph"
        self.cbm = t / "cbm/bin/codebase-memory-mcp"
        self.cbmhome = t / "cbmhome"
        self.semble = t / "semble/bin/python"
        self.graphify = t / "graphify/bin/graphify"
        self.repowise = t / "repowise/bin/repowise"
        self.gpt_tokenizer = t / "npm/node_modules/gpt-tokenizer/esm/encoding/o200k_base.js"

    def corpus(self, split, repo):
        return self.root / ("repos" if split == "dev" else "heldout") / repo

    def data(self, split):
        return self.work / "dev" if split == "dev" else self.root / "sealed" / NAME

    def env(self, tool, tag):
        """A private home per tool and use; telemetry off everywhere."""
        home = self.work / "homes" / f"{tool}-{tag}"
        home.mkdir(parents=True, exist_ok=True)
        e = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "data"),
                 XDG_CACHE_HOME=str(home / "cache"), DO_NOT_TRACK="1", CODEGRAPH_TELEMETRY="0")
        e.pop("PYTHONPATH", None)
        if tool == "cbm":
            e.update(HOME=str(self.cbmhome), CBM_CACHE_DIR=str(home / "cbm"))
        if tool == "repowise":
            e.update(REPOWISE_TELEMETRY_DISABLED="1", REPOWISE_OFFLINE="1", REPOWISE_SKIP_EDITOR_SETUP="1")
        if tool == "semble":
            e.setdefault("HF_HUB_OFFLINE", "1")  # never fetch; a local model is used when named
        if tool == "graphify" and (self.work / "wd").is_dir():
            e["PYTHONPATH"] = str(self.work / "wd")  # watchdog, the documented extra of `graphify watch`
        return e


def export_tree(repo: Path, commit: str, dst: Path):
    """Write the exact tree of `commit` to dst (no .gitattributes export rules) as a new repository."""
    shutil.rmtree(dst, ignore_errors=True)
    dst.mkdir(parents=True)
    index = dst.with_name(dst.name + ".index")
    index.unlink(missing_ok=True)
    env = dict(os.environ, GIT_INDEX_FILE=str(index))
    git(repo, "read-tree", commit, env=env)
    git(repo, "checkout-index", "-a", "-f", f"--prefix={dst}/", env=env)
    index.unlink(missing_ok=True)
    git(dst, "init", "-q")
    git(dst, "add", "-A")
    git(dst, "-c", "user.name=bench", "-c", "user.email=bench@example.invalid", "commit", "-qm", "snapshot")


class Mcp:
    """Newline-delimited JSON-RPC over stdio."""

    def __init__(self, cmd, cwd, env, tries=6):
        for left in range(tries - 1, -1, -1):  # a server may refuse while a shared daemon is shutting down
            try:
                self.log = []
                return self.open(cmd, cwd, env)
            except (RuntimeError, OSError):
                self.close()
                if not left:
                    raise
                time.sleep(3)

    def open(self, cmd, cwd, env):
        self.p = subprocess.Popen([str(c) for c in cmd], cwd=cwd, env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.n, self.buf = 0, b""
        self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "bench", "version": "1"}})
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, msg):
        self.p.stdin.write(json.dumps(msg).encode() + b"\n")
        self.p.stdin.flush()

    def request(self, method, params, timeout=300.0):
        self.n += 1
        self._send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        end = time.monotonic() + timeout
        while True:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                if line.strip():
                    msg = json.loads(line)
                    if msg.get("id") == self.n and "method" not in msg:
                        if "error" in msg:
                            raise RuntimeError(f"mcp error: {msg['error']}")
                        return msg["result"]
            left = end - time.monotonic()
            if left <= 0:
                raise TimeoutError(method)
            if select.select([self.p.stdout], [], [], left)[0]:
                chunk = os.read(self.p.stdout.fileno(), 1 << 16)
                if not chunk:
                    raise RuntimeError("mcp server closed the connection")
                self.buf += chunk

    def call(self, tool, args, timeout=300.0, soft=False):
        """Text of the answer. A tool error raises, or is returned as None with soft=True."""
        r = self.request("tools/call", {"name": tool, "arguments": args}, timeout)
        text = "\n".join(c.get("text", "") for c in r.get("content", []))
        self.log.append(text)
        if r.get("isError"):
            if soft:
                return None
            raise RuntimeError(f"{tool}: {text[:300]}")
        return text

    def close(self):
        with contextlib.suppress(OSError):
            self.p.stdin.close()
        try:
            self.p.wait(20)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.p.stdout.close()


def stop_codegraph_daemon(project: Path):
    """Stop only the background server that belongs to our own copy."""
    for f in (project / ".codegraph").glob("*.pid"):
        with contextlib.suppress(Exception):
            m = re.search(r"\d+", f.read_text())
            pid = int(m.group())
            if str(project) in Path(f"/proc/{pid}/cmdline").read_text() or \
                    "codegraph" in Path(f"/proc/{pid}/cmdline").read_text():
                os.kill(pid, signal.SIGTERM)


# ------------------------------------------------------------------ mining
NOT_SOURCE = re.compile(
    r"(^|/)(tests?|__tests__|testing|testdata|specs?|fixtures?|e2e|bench(es|marks?)?|perf-measures|examples?|"
    r"_?examples|docs?|docs_src|scripts?|website|www|site|play|playground|runtime-tests|\.github|xtask|"
    r"node_modules|vendor|dist)/|(^|/)(test_[^/]*|conftest|setup|noxfile|tests)\.(py|rs)$|_test\.go$|"
    r"[._-](test|spec|bench)\.[a-z]+$|\.d\.ts$|\.config\.[a-z]+$|(^|/)__version__\.py$|(^|/)build\.rs$")
CONVENTIONAL = re.compile(r"^(?:\W*\s*)?([a-z]+)(\([^)]*\))?!?:\s", re.I)
GOOD_TYPES = {"fix", "feat", "feature", "perf", "bug", "bugfix", "hotfix"}
GOOD = re.compile(r"\b(fix(e[sd]|ing)?|bug|add(s|ed)?|support(s|ed)?|allow(s|ed)?|prevent|avoid|handle[sd]?|correct(ly)?|"
                  r"implement(ed)?|ensure|introduce|improve|don't|do not|make|respect|raise|return|use|accept|"
                  r"expose|enable|stop|preserve|validate|feature)\b", re.I)
BAD = re.compile(r"\b(bump|release|typos?|changelog|readme|docs?|docstrings?|documentation|lint(er|ing)?|format(ting)?|"
                 r"refactor(ing)?|ci|tests?|deps|dependenc(y|ies)|upgrade|merge|revert|translations?|clean ?up|"
                 r"rename|mypy|ruff|pre-commit|copyright|version|workflow|coverage|comments?)\b", re.I)
HUNK = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", re.M)


def is_source(path):
    return path.endswith(CODE_EXT) and not NOT_SOURCE.search(path)


def wanted_subject(subject):
    if subject.lower().startswith(("revert", "merge")):
        return False
    m = CONVENTIONAL.match(subject)
    if m:
        return m.group(1).lower() in GOOD_TYPES
    return bool(GOOD.search(subject)) and not BAD.search(subject)


def make_query(message, changed):
    text = re.sub(r"<!--.*?-->", " ", message, flags=re.S)
    text = "\n".join(l for l in text.splitlines()
                     if not re.match(r"\s*([A-Z][\w-]*-by|Signed-off|Change-Id|PiperOrigin\S*):", l, re.I)
                     and not re.match(r"\s*[-=*_]{3,}\s*$", l))
    text = re.sub(r"https?://\S+", " ", text)
    names = set()
    for p in changed:
        parts = p.split("/")
        stem = [*parts[:-1], parts[-1].rsplit(".", 1)[0]]
        names.add(parts[-1])
        for i in range(len(parts) - 1):
            names.add("/".join(parts[i:]))
            names.add("/".join(stem[i:]))
        if len(parts) > 1:  # python/rust module spelling of the same path
            names.add(".".join(stem[-2:]))
            names.add("::".join(stem[-2:]))
    for n in sorted(names, key=len, reverse=True):
        text = re.sub(r"(?<![\w/])(?:[\w.@-]+/)*" + re.escape(n) + r"(?![\w/])", " ", text)
    text = re.sub(r"\(?(?:\b(?:close[sd]?|fixe?[sd]?|resolve[sd]?|refs?|see|gh)\b:?\s*)?(?<!\w)#\d+\)?", " ", text, flags=re.I)
    text = re.sub(r"[ \t]+", " ", text)
    text = re.sub(r" *\n\s*", "\n", text).strip()
    if len(text) > 480:
        text = text[:481].rsplit(None, 1)[0][:480]
    return text


def blob_lines(repo, commit, path):
    r = sh(["git", "-C", repo, "show", f"{commit}:{path}"], check=False)
    return None if r.returncode else r.stdout.decode("utf-8", "replace").split("\n")


def line_map(repo, old, new, path):
    """{line in new: line in old} for the lines git leaves unchanged between the two versions."""
    a, b = blob_lines(repo, old, path), blob_lines(repo, new, path)
    if a is None or b is None:
        return None, None
    diff = git(repo, "diff", "-U0", "--no-renames", "--no-ext-diff", old, new, "--", path)
    mapping, ia, ib = {}, 1, 1
    for m in HUNK.finditer(diff):
        sa, ca, sb, cb = int(m[1]), int(m[2] or 1), int(m[3]), int(m[4] or 1)
        if ca == 0:
            sa += 1
        if cb == 0:
            sb += 1
        while ib < sb:
            mapping[ib] = ia
            ia, ib = ia + 1, ib + 1
        ia, ib = sa + ca, sb + cb
    while ib <= len(b) and ia <= len(a):
        mapping[ib] = ia
        ia, ib = ia + 1, ib + 1
    for n, o in mapping.items():
        if b[n - 1] != a[o - 1]:
            return None, None
    return mapping, a


def carry(repo, snap, parent, commit, files):
    """Truth of a commit on the snapshot, or None when one hunk cannot be carried exactly."""
    truth = []
    for path in files:
        mapping, old = line_map(repo, snap, parent, path)
        if mapping is None:
            return None
        inline_tests = next((i for i, l in enumerate(old, 1) if re.match(r"\s*#\[cfg\(test\)\]", l)
                             and re.match(r"\s*(pub )?mod \w+ *\{", old[i] if i < len(old) else "")), 10**9)
        diff = git(repo, "diff", "-U0", "--no-renames", "--no-ext-diff", parent, commit, "--", path)
        for m in HUNK.finditer(diff):
            start, count = int(m[1]), int(m[2] or 1)
            pre = list(range(start, start + count)) if count else [n for n in (start, start + 1) if n > 0]
            got = [mapping.get(n) for n in pre]
            if None in got and not count and got[0] and len(pre) == 2 and pre[1] not in mapping:
                return None
            if None in got or any(y - x != 1 for x, y in zip(got, got[1:])):
                return None
            if got[0] >= inline_tests:
                continue
            truth.append({"path": path, "start": got[0], "end": got[-1], "insert": not count})
    return truth or None


def mine(ctx, split, repo):
    out = ctx.data(split) / repo / "questions.json"
    cached = load(out)
    if cached and cached.get("version") == VERSION:
        return cached
    src = ctx.corpus(split, repo)
    log = git(src, "log", "--no-merges", "--format=%H%x1f%P%x1f%s%x1f%B%x1e")
    commits = {}
    stats = Counter()
    for rec in log.split("\x1e"):
        f = rec.strip("\n").split("\x1f")
        if len(f) < 4 or not f[1] or not wanted_subject(f[2]):
            continue
        sha, parent = f[0], f[1].split()[0]
        if sh(["git", "-C", src, "cat-file", "-e", parent + "^{tree}"], check=False).returncode:
            continue
        rows = [l.split("\t") for l in git(src, "diff-tree", "-r", "--no-renames", "--name-status", parent, sha).splitlines()]
        code = [r for r in rows if is_source(r[1])]
        mod = sorted(r[1] for r in code if r[0] == "M")
        stats["fix_or_feature"] += 1
        if not 1 <= len(mod) <= 5 or any(r[0] not in "MA" for r in code):
            continue
        q = make_query(f[3], [r[1] for r in rows])
        if len(re.findall(r"[^\W\d_]{3,}", q)) < 4:
            continue
        stats["shape_ok"] += 1
        commits[sha] = (parent, mod, q)
    chain = git(src, "rev-list", "--first-parent", "HEAD").split()
    best = ([], None)
    for k in sorted({*range(10, 400, 10), *range(400, 3000, 50), len(chain) - 1}):
        if k >= len(chain):
            break
        snap, kept = chain[k], []
        window = git(src, "rev-list", "--no-merges", f"{snap}..HEAD").split()
        cand = [c for c in window if c in commits]
        if len(cand) < PER_REPO:
            continue
        seen = set()
        for c in cand:
            parent, mod, q = commits[c]
            truth = None if q in seen else carry(src, snap, parent, c, mod)
            if truth:
                seen.add(q)
                kept.append({"commit": c, "query": q, "files": sorted({t["path"] for t in truth}), "hunks": truth})
        if len(kept) > len(best[0]):
            best = (kept, snap, k, len(cand))
        if len(kept) >= PER_REPO:
            break
    kept, snap = best[0], best[1]
    rng = random.Random(f"{SEED}:{repo}")
    if len(kept) > PER_REPO:
        kept = sorted(rng.sample(kept, PER_REPO), key=lambda x: x["commit"])
    for i, q in enumerate(kept):
        q["id"] = f"{repo}-{i:02d}"
    res = {"version": VERSION, "repo": repo, "snapshot": snap, "commits_back": best[2] if snap else None,
           "candidates_in_window": best[3] if snap else 0, "mapped": len(best[0]), "stats": dict(stats), "questions": kept}
    export_tree(src, snap, ctx.work / "snap" / split / repo)
    store(out, res)
    return res


class Snapshot:
    def __init__(self, path):
        self.path, self.cache = Path(path), {}

    def lines(self, rel):
        if rel not in self.cache:
            f = self.path / rel
            try:
                self.cache[rel] = f.read_text("utf-8", "replace").split("\n") if f.is_file() else None
            except OSError:
                self.cache[rel] = None
        return self.cache[rel]


# ------------------------------------------------------------------ answers -> (path, line) sets
PACK_HEAD = re.compile(r"^=== (\S.*?):(\d+)-(\d+)$")
CODARIS_HEAD = re.compile(r"^[a-z][a-z ]*? (\S+):(\d+)(?:-(\d+))? \[")
CODARIS_HEAD_BARE = re.compile(r"^[a-z][a-z ]*? (\S+\.\w+):(\d+)(?:-(\d+))?(?:\s|$)")
CG_CTX_HEAD = re.compile(r"^#### .* \((\S+):(\d+)\)$")
CG_EXP_HEAD = re.compile(r"^\*\*`([^`]+)`\*\*")
NUMBERED = re.compile(r"^\s*(\d+)(?:\t| {2}|: ?)(.*)$")
POINTER = re.compile(r"(?<![\w/])([\w.@+-]+(?:/[\w.@+\[\]-]+)*\.[A-Za-z]+):(\d+)(?:-(\d+))?")
CG_RELATED = re.compile(r"^- (\S+\.\w+): (.*)$")


def shown_lines(kind, text):
    """[(path, line, text)] of the source lines printed by a tool."""
    out, cur = [], None
    if kind == "numbered":
        path = None
        for l in text.split("\n"):
            m = CG_EXP_HEAD.match(l)
            if m:
                path = m[1]
                continue
            m = re.match(r"^(\d+)\t(.*)$", l)
            if m and path:
                out.append((path, int(m[1]), m[2]))
        return out
    fence = False
    for l in text.split("\n"):
        if kind == "pack":
            m = PACK_HEAD.match(l)
            if m:
                cur = [m[1], int(m[2])]
                continue
            if cur:
                out.append((cur[0], cur[1], l))
                cur[1] += 1
        elif kind == "codaris":
            if l.startswith("  "):
                if cur:
                    out.append((cur[0], cur[1], l[2:]))
                    cur[1] += 1
                continue
            m = CODARIS_HEAD.match(l) or CODARIS_HEAD_BARE.match(l)
            if m:
                cur = [m[1], int(m[2])]
                rest = l[m.end():].split("]", 1)[-1] if "[" in l[:m.end()] else l[m.end():]
                rest = re.sub(r"^ -> \S+:\d+", "", rest).strip()
                if rest:
                    out.append((cur[0], cur[1], "\0" + rest))  # one-line site, may be shortened
            else:
                cur = None
        elif kind == "codegraph_context":
            m = CG_CTX_HEAD.match(l)
            if m and not fence:
                cur = [m[1], int(m[2])]
            elif l.startswith("```"):
                fence = not fence
                if not fence:
                    cur = None
            elif fence and cur:
                out.append((cur[0], cur[1], l))
                cur[1] += 1
    return out


KIND = {"codaris": "codaris", "codegraph_context": "codegraph_context", "codegraph_explore": "numbered"}


def verify(shown, snap):
    """Printed lines whose text really is that line of the file. Returns (set, lines that do not match)."""
    good, bad = set(), 0
    for path, n, text in shown:
        src = snap.lines(path)
        site = text.startswith("\0")
        text = text.lstrip("\0").replace("\u200b", "").strip()  # codaris breaks ``` inside excerpts
        real = src[n - 1].strip() if src and 0 < n <= len(src) else None
        if real is not None and (real == text or (site and len(text) >= 6 and real.startswith(text.rstrip("….")))):
            good.add((path, n))
        elif text:
            bad += 1
    return good, bad


def evaluate(tool, text, q, snap):
    good, bad = verify(shown_lines(KIND.get(tool, "pack"), text), snap)
    solid = {(p, n) for p, n in good if snap.lines(p)[n - 1].strip()}
    files = q["files"]
    named = sum(bool(re.search(r"(?<![\w/.-])" + re.escape(f) + r"(?![\w/-])", text)) for f in files)
    points = {(m[1], int(m[2]), int(m[3] or m[2])) for m in POINTER.finditer(text)}
    for l in text.split("\n"):
        m = CG_RELATED.match(l)
        if m:
            points |= {(m[1], int(n), int(n)) for n in re.findall(r":(\d+)", m[2])}
    near = lambda pool, h: any(p == h["path"] and h["start"] - 5 <= n <= h["end"] + 5 for p, n in pool)
    stated = lambda h: any((h["path"] == p or h["path"].endswith("/" + p)) and s <= h["end"] + 5 and e >= h["start"] - 5
                           for p, s, e in points)
    hunks = q["hunks"]
    want = {(h["path"], n) for h in hunks for n in range(h["start"], h["end"] + 1)}
    want = {w for w in want if snap.lines(w[0])[w[1] - 1].strip()} or want
    region = {(h["path"], n) for h in hunks for n in range(h["start"] - 5, h["end"] + 6)}
    fileset = set(files)
    return {"file_recall": named / len(files),
            "file_shown_recall": len({p for p, _ in solid} & fileset) / len(files),
            "hunk_recall": sum(near(good, h) for h in hunks) / len(hunks),
            "hunk_or_pointer_recall": sum(near(good, h) or stated(h) for h in hunks) / len(hunks),
            "line_recall": len(want & good) / len(want),
            "line_precision": sum(p in fileset for p, _ in solid) / len(solid) if solid else 0.0,
            "region_precision": len(solid & region) / len(solid) if solid else 0.0,
            "lines_shown": len(solid), "lines_not_matching": bad}


# ------------------------------------------------------------------ controls
STOP = set("the a an and or of to in on for with is are be was were by from as at it its this that these those not no "
           "when if then than so we i you he they them our your can could should would will may might must do does did "
           "done has have had there here which who what where how why all any some more less other into out over under "
           "via per also only just now still because while after before about same such each both but".split())
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|\d+")


def terms(text):
    out = []
    for w in WORD.findall(text):
        parts = [p.lower() for p in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", w)]
        out += parts
        if len(parts) > 1:
            out.append(w.lower())
    return out


class Bm25:
    """Files and single lines of the snapshot's code files, ranked with Okapi BM25."""

    def __init__(self, path):
        self.files = [f for f in git(path, "ls-files").splitlines() if f.endswith(CODE_EXT)]
        snap = Snapshot(path)
        self.text = {f: snap.lines(f) or [] for f in self.files}
        self.fdocs = {f: Counter(terms("\n".join(ls))) for f, ls in self.text.items()}
        self.ldocs = {(f, i): Counter(terms(l)) for f, ls in self.text.items() for i, l in enumerate(ls, 1) if l.strip()}
        self.stats = []
        for docs in (self.fdocs, self.ldocs):
            df = Counter(t for d in docs.values() for t in d)
            size = {k: sum(d.values()) for k, d in docs.items()}
            self.stats.append((df, size, sum(size.values()) / max(1, len(docs)), len(docs)))

    def rank(self, query, lines):
        docs, (df, size, mean, n) = (self.ldocs, self.stats[1]) if lines else (self.fdocs, self.stats[0])
        k1, b = 1.2, 0.75
        qs = [t for t in dict.fromkeys(terms(query)) if t not in STOP and df.get(t)]
        idf = {t: math.log(1 + (n - df[t] + .5) / (df[t] + .5)) for t in qs}
        res = []
        for key, d in docs.items():
            s = sum(idf[t] * d[t] * (k1 + 1) / (d[t] + k1 * (1 - b + b * size[key] / mean)) for t in qs if t in d)
            if s:
                res.append((-s, key))
        return res

    def heads(self, query):
        return pack([(f, 1, self.text[f]) for _, f in sorted(self.rank(query, False))[:40]])

    def windows(self, query):
        order = {f: i for i, (_, f) in enumerate(sorted(self.rank(query, False)))}
        blocks, seen = [], set()
        for _, _, (f, n) in sorted((s, order.get(k[0], 10**6), k) for s, k in self.rank(query, True))[:400]:
            if (f, n) in seen:
                continue
            todo = [i for i in range(max(1, n - 10), min(len(self.text[f]), n + 10) + 1) if (f, i) not in seen]
            run = []
            for i in [*todo, None]:
                if run and (i is None or i != run[-1] + 1):
                    blocks.append((f, run[0], [self.text[f][j - 1] for j in run]))
                    run = []
                if i is not None:
                    run.append(i)
                    seen.add((f, i))
        return pack(blocks)


def pack(blocks, limit=max(BUDGETS) + 400):
    """Ranked source blocks as text, whole blocks until the largest budget is certainly filled."""
    parts, used = [], 0
    for path, start, lines in blocks:
        part = f"=== {path}:{start}-{start + len(lines) - 1}\n" + "\n".join(lines) + "\n"
        parts.append(part)
        used += tokens(part)
        if used > limit:
            break
    return "".join(parts)


# ------------------------------------------------------------------ rivals, part 1
def cbm_blocks(call, project, base, query, limit=40, want=max(BUDGETS) + 400):
    """BM25 symbol search, then each symbol's source in rank order. Outlines have no source and are skipped."""
    rows = json.loads(call("search_graph", {"project": project, "query": query, "limit": limit, "format": "json"}))
    cols = rows.get("cols", [])
    blocks, used, seen = [], 0, set()
    for row in rows.get("rows", []):
        r = dict(zip(cols, row))
        text = call("get_code_snippet", {"project": project, "qualified_name": r["qn"], "format": "json"}, soft=True)
        snip = json.loads(text) if text and text.startswith("{") else {}
        if not snip.get("source") or not snip.get("file_path") or snip["source"].startswith("(source not available)"):
            continue  # built-ins and nodes without a file
        path = snip["file_path"]
        path = path[len(str(base)) + 1:] if path.startswith(str(base)) else path
        start, lines = snip["start_line"], snip["source"].rstrip("\n").split("\n")
        span = {(path, start + i) for i in range(len(lines))}
        if span <= seen:
            continue
        seen |= span
        blocks.append((path, start, lines))
        used += tokens(snip["source"])
        if used > want:
            break
    return blocks


SEMBLE_CODE = r"""
import json, sys
from semble.index.index import SembleIndex
ix = SembleIndex.from_path(sys.argv[1])
out = []
for q in json.load(sys.stdin):
    out.append([[r.chunk.file_path, r.chunk.start_line, r.chunk.content] for r in ix.search(q, top_k=40)])
print("\n@@" + json.dumps(out))
"""


def semble_search(ctx, base, queries, tag):
    r = sh([ctx.semble, "-I", "-c", SEMBLE_CODE, base], env=ctx.env("semble", tag), stdin=json.dumps(queries).encode(), check=False)
    if r.returncode:
        raise RuntimeError(r.stderr.decode(errors="replace").strip().splitlines()[-1][:300])
    fix = lambda p: os.path.relpath(p, base) if os.path.isabs(p) else p
    return [[(fix(p), s, t.rstrip("\n").split("\n")) for p, s, t in res]
            for res in json.loads(r.stdout.decode().rsplit("\n@@", 1)[1])]


def answers(ctx, split, repo, tool, questions, qhash, only_cached=False):
    """{question id: {"text": ...} or {str(budget): ...}}; cached per tool (codaris: per label and binary)."""
    stamp = f"{VERSION}:{qhash}" + ADAPTER.get(tool, "")
    slot = tool
    if tool == "codaris":
        slot = f"codaris-{ctx.label}"
        stamp += ":" + hashlib.sha256(ctx.codaris.read_bytes()).hexdigest()
    out = ctx.data(split) / repo / f"answers-{slot}.json"
    cached = load(out)
    if cached and cached["stamp"] == stamp and not (cached.get("unavailable") and not getattr(ctx, "semble_down", None)):
        return cached
    if only_cached:
        return None
    if tool == "semble" and getattr(ctx, "semble_down", None):  # the model did not load a moment ago
        return {"answers": {}, "errors": {}, "unavailable": ctx.semble_down}
    base = ctx.work / "snap" / split / repo
    if not base.exists():
        export_tree(ctx.corpus(split, repo), load(ctx.data(split) / repo / "questions.json")["snapshot"], base)
    res = {"stamp": stamp, "answers": {}, "errors": {}}
    private = ctx.work / "index" / slot / f"{split}-{repo}"
    if tool not in ("ctl_file_heads", "ctl_line_windows"):  # each tool gets its own clean copy
        shutil.rmtree(private, ignore_errors=True)
        private.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(base, private, symlinks=True)
    env = ctx.env(slot.split("-")[0].split("_")[0], f"p1-{split}-{repo}-{slot}")

    def each(fn):
        for q in questions:
            try:
                res["answers"][q["id"]] = fn(q["query"])
            except Exception as e:  # recorded as an error, never as an empty answer
                res["errors"][q["id"]] = f"{type(e).__name__}: {e}"[:300]

    if tool == "codaris":
        mcp = Mcp([ctx.codaris, "mcp"], private, env)
        res["version"] = sh([ctx.codaris, "version"], env=env).stdout.decode().strip()
        each(lambda q: {str(b): mcp.call("codaris_context", {"task": q, "budget_tokens": b}) for b in BUDGETS})
        mcp.close()
    elif tool.startswith("codegraph"):
        sh([ctx.codegraph, "init", private], env=env)
        cmd = tool.split("_")[1]
        each(lambda q: {"text": sh([ctx.codegraph, cmd, "-p", private, "--", q], env=env).stdout.decode("utf-8", "replace")})
        stop_codegraph_daemon(private)
    elif tool == "cbm":
        mcp = Mcp([ctx.cbm], private, env)
        mcp.call("index_repository", {"repo_path": str(private), "name": f"p1_{split}_{repo}"}, 600)
        each(lambda q: {"text": pack(cbm_blocks(mcp.call, f"p1_{split}_{repo}", private, q))})
        mcp.close()
    elif tool == "semble":
        try:
            for q, blocks in zip(questions, semble_search(ctx, private, [q["query"] for q in questions], f"p1-{split}-{repo}")):
                res["answers"][q["id"]] = {"text": pack(blocks)}
        except Exception as e:
            res["unavailable"] = ctx.semble_down = str(e)
    else:
        bm = Bm25(base)
        each(lambda q: {"text": bm.heads(q) if tool == "ctl_file_heads" else bm.windows(q)})
    store(out, res)
    return res


# ------------------------------------------------------------------ statistics
def boot(diffs, seed="ci"):
    rng = random.Random(f"{SEED}:{seed}")
    n = len(diffs)
    if not n:
        return None
    means = sorted(sum(rng.choices(diffs, k=n)) / n for _ in range(2000))
    return [round(sum(diffs) / n, 4), round(means[49], 4), round(means[1949], 4)]


METRICS = ("file_recall", "file_shown_recall", "hunk_recall", "hunk_or_pointer_recall", "line_recall",
           "line_precision", "region_precision")


def part1(ctx, tools):
    result = {}
    for split, repos in (("dev", DEV), ("heldout", HELD)):
        repos = [r for r in repos if not ctx.repos or r in ctx.repos]
        if not repos:
            continue
        rows, info, unavailable, errors, raw = [], {}, {}, Counter(), {t: [] for t in tools}
        native = {b: [] for b in BUDGETS}
        for repo in repos:
            cached = (load(ctx.data(split) / repo / "questions.json") or {}).get("version") == VERSION
            with contextlib.nullcontext() if cached else cpu_lock(ctx.root):
                mined = mine(ctx, split, repo)
            qs = mined["questions"]
            info[repo] = {k: mined[k] for k in ("commits_back", "candidates_in_window", "mapped")} | {"questions": len(qs)}
            if split == "dev":
                info[repo]["snapshot"] = mined["snapshot"]
            qhash = hashlib.sha256(json.dumps(qs, sort_keys=True).encode()).hexdigest()[:16]
            snap = Snapshot(ctx.work / "snap" / split / repo)
            missing = [t for t in tools if not answers(ctx, split, repo, t, qs, qhash, only_cached=True)]
            with cpu_lock(ctx.root) if missing else contextlib.nullcontext():
                for tool in missing:
                    answers(ctx, split, repo, tool, qs, qhash)
            for tool in tools:
                t0 = time.time()
                ans = answers(ctx, split, repo, tool, qs, qhash)
                print(f"[{split}] {repo} {tool}: {len(ans['answers'])}/{len(qs)} answers, {time.time() - t0:.1f}s"
                      + (f", unavailable" if ans.get("unavailable") else ""), file=sys.stderr, flush=True)
                if ans.get("unavailable"):
                    unavailable[tool] = ans["unavailable"]
                    continue
                errors[tool] += len(ans["errors"])
                for q in qs:
                    a = ans["answers"].get(q["id"], {"text": ""})
                    if "text" in a:
                        raw[tool].append(tokens(a["text"]))
                    for b in BUDGETS:
                        full = a.get(str(b), a.get("text", ""))
                        if tool == "codaris" and q["id"] in ans["answers"]:
                            native[b].append((tokens(full), full))
                        text = cut(full, b)
                        rows.append({"q": q["id"], "repo": repo, "tool": tool, "budget": b, "used": tokens(text),
                                     "error": q["id"] in ans["errors"], **evaluate(tool, text, q, snap)})
        live = [t for t in tools if t not in unavailable]
        mean = lambda sel, m: round(statistics.fmean(r[m] for r in sel), 4) if sel else None
        table = {}
        for t in live:
            table[t] = {}
            for b in BUDGETS:
                sel = [r for r in rows if r["tool"] == t and r["budget"] == b]
                table[t][str(b)] = {m: mean(sel, m) for m in METRICS} | {
                    "mean_tokens": mean(sel, "used"), "over_budget": sum(r["used"] > b for r in sel),
                    "lines_shown": mean(sel, "lines_shown"), "lines_not_matching": sum(r["lines_not_matching"] for r in sel)}
        index = {(r["tool"], r["budget"], r["q"]): r for r in rows}
        ids = sorted({r["q"] for r in rows})
        cis = {}
        for b in BUDGETS:
            for m in METRICS:
                vs = {}
                for t in live:
                    if t != "codaris":
                        vs[t] = boot([index["codaris", b, i][m] - index[t, b, i][m] for i in ids], f"{split}{b}{m}{t}")
                best = max((t for t in live if t != "codaris"), key=lambda t: table[t][str(b)][m])
                cis.setdefault(str(b), {})[m] = {"best_rival": best, "vs": vs}
        per_repo = {repo: {t: {str(b): {m: mean([r for r in rows if r["repo"] == repo and r["tool"] == t and r["budget"] == b], m)
                                       for m in ("file_recall", "hunk_recall", "line_recall", "line_precision")}
                               for b in BUDGETS} for t in live} for repo in repos}
        entry = {"questions": len(ids), "repos": info, "pooled": table, "per_repo": per_repo,
                 "codaris_minus_rival_ci95": cis, "errors": dict(errors), "unavailable": unavailable,
                 "native_answer_tokens": {t: {"median": statistics.median(v), "max": max(v)} for t, v in raw.items() if v},
                 "codaris_native_budget": native_budget(ctx, native)}
        if split == "dev":
            entry["detail"] = [{**{k: q[k] for k in ("id", "commit", "query", "hunks")},
                                "scores": {t: {str(b): [round(index[t, b, q["id"]][m], 3) for m in
                                                        ("file_recall", "hunk_recall", "line_recall", "line_precision")]
                                               for b in BUDGETS} for t in live}}
                               for repo in repos for q in load(ctx.data("dev") / repo / "questions.json")["questions"]]
        result[split] = entry
    return result


def native_budget(ctx, native):
    """How often codaris' own answer, before our cut, respects the budget it was given."""
    out = {}
    for b, items in native.items():
        if not items:
            continue
        counts = {"our_counter": [n for n, _ in items], "bytes_div_4": [len(t.encode()) / 4 for _, t in items]}
        exact = exact_tokens(ctx, [t for _, t in items])
        if exact:
            counts["o200k_base"] = exact
        out[str(b)] = {k: {"within": round(sum(n <= b for n in v) / len(v), 4), "mean_use": round(statistics.fmean(v) / b, 3),
                           "max_use": round(max(v) / b, 3)} for k, v in counts.items()}
    return out


def exact_tokens(ctx, texts):
    if not ctx.gpt_tokenizer.exists():
        return None
    code = f"import {{encode}} from {json.dumps(str(ctx.gpt_tokenizer))};let s='';for await(const c of process.stdin)s+=c;" \
           "console.log(JSON.stringify(JSON.parse(s).map(x=>encode(x,{allowedSpecial:'all'}).length)))"
    try:
        return json.loads(sh(["node", "--input-type=module", "-e", code], stdin=json.dumps(texts).encode()).stdout)
    except Exception:
        return None


# ------------------------------------------------------------------ part 2: edits
DEF = {".py": re.compile(r"^(?:async )?def (\w+)\("),
       ".go": re.compile(r"^func (?:\([^)]*\) )?(\w+)\("),
       ".ts": re.compile(r"^(?:export )?(?:default )?(?:async )?(?:function (\w+)\s*[(<]|const (\w+)\b[^=]*= (?:async )?(?:<.*>)?\()")}
DEF[".tsx"] = DEF[".ts"]
ANYDEF = r"\b(?:def|func|function|const|let|var|class|type|interface|enum)\s+(?:\([^)]*\)\s*)?"


def plan_edits(ctx, split, repo):
    out = ctx.data(split) / repo / "edits.json"
    cached = load(out)
    if cached and cached["version"] == VERSION:
        return cached
    src = ctx.corpus(split, repo)
    head = git(src, "rev-parse", "HEAD").strip()
    pristine = ctx.work / "stale" / f"{split}-{repo}-pristine"
    export_tree(src, head, pristine)
    snap = Snapshot(pristine)
    files = [f for f in git(pristine, "ls-files").splitlines()
             if Path(f).suffix in DEF and not f.endswith(".d.ts") and not re.search(r"(^|/)(docs?|docs_src|examples?|website|www)/", f)]
    everything = {f: "\n".join(snap.lines(f) or []) for f in files}
    joined = "\n".join(everything.values())
    defs = Counter(re.findall(ANYDEF + r"(\w+)", joined))
    rng = random.Random(f"{SEED}:edits:{repo}")
    pool = {}
    for f in files:
        rx, lines = DEF[Path(f).suffix], snap.lines(f)
        for i, l in enumerate(lines, 1):
            m = rx.match(l)
            name = m and next(g for g in m.groups() if g)
            if not name or len(name) < 5 or defs[name] != 1 or name in ("setup", "TestMain") or \
                    (i > 1 and lines[i - 2].lstrip().startswith("@")):
                continue
            if sum(bool(re.search(rf"\b{name}\b", t)) for t in everything.values()) <= 15:
                pool.setdefault(f, []).append((name, i))
    order = sorted(pool)
    rng.shuffle(order)
    order.sort(key=lambda f: not is_source(f))  # source files first, tests only when they run out
    kinds = ["insert", "rename", "delete", "move"] * 2
    picks, edits = [], []
    for k, kind in enumerate(kinds):
        shared = [f for f in order if f not in {p for p, kd in picks if kd in ("delete", "move")}]
        fresh = [f for f in order if f not in {p for p, _ in picks}]
        cand = fresh or (shared if kind in ("insert", "rename") else [])
        if not cand:
            continue
        f = cand[0]
        used = {e["name"] for e in edits}
        names = [d for d in pool[f] if d[0] not in used]
        if not names:
            continue
        name, line = rng.choice(names)
        picks.append((f, kind))
        edits.append({"kind": kind, "path": f, "name": name, "line": line})
    homes = [f for f in order if is_source(f)] or order
    for k in range(2):
        host = rng.choice(homes)
        ext = Path(host).suffix
        name = ("bench_probe_%s" if ext == ".py" else "benchProbe%s") % ("alpha", "Omega")[k]
        edits.append({"kind": "add", "path": str(Path(host).with_name(f"bench_added_{k}{ext}")), "host": host, "name": name, "line": 5})
    rng.shuffle(edits)
    res = {"version": VERSION, "head": head, "edits": edits}
    store(out, res)
    return res


def apply_edit(root: Path, e):
    """Edit in place. Returns {"gone": [(name, path or None)], "want": [(name, path, line)]}."""
    f, name = root / e["path"], e["name"]
    ext = Path(e["path"]).suffix
    current = lambda: next(i for i, l in enumerate(f.read_text("utf-8").split("\n"), 1)
                           if (m := DEF[ext].match(l)) and name in m.groups())
    if e["kind"] == "insert":
        at = current()
        lines = f.read_text("utf-8").split("\n")
        mark = "#" if ext == ".py" else "//"
        f.write_text("\n".join(lines[:at - 1] + [f"{mark} bench inserted line {i}" for i in range(7)] + lines[at - 1:]), "utf-8")
        return {"gone": [], "want": [(name, e["path"], at + 7)]}
    if e["kind"] == "rename":
        at, new = current(), name + ("_zq7" if ext == ".py" else "Zq7")
        for g in root.rglob(f"*"):
            rel = g.relative_to(root)
            if g.suffix in DEF and g.is_file() and not any(p.startswith(".") or p in ("graphify-out", "node_modules") for p in rel.parts):
                t = g.read_text("utf-8", "surrogateescape")
                if re.search(rf"\b{name}\b", t):
                    with open(g, "w", encoding="utf-8", errors="surrogateescape", newline="") as fh:
                        fh.write(re.sub(rf"\b{name}\b", new, t))
        return {"gone": [(name, None)], "want": [(new, e["path"], at)]}
    if e["kind"] == "delete":
        f.unlink()
        return {"gone": [(name, None)], "want": []}
    if e["kind"] == "move":
        at, dst = current(), f.with_name("bench_moved_" + f.name)
        os.rename(f, dst)
        return {"gone": [(name, e["path"])], "want": [(name, str(dst.relative_to(root)), at)]}
    body = {".py": f'"""Probe."""\n\n\n# probe\ndef {name}(value):\n    return value + 1\n',
            ".go": "{}\n\n\n// probe\nfunc " + name + "(value int) int {\n\treturn value + 1\n}\n"}.get(
        ext, f"// Probe\n\n\n// probe\nexport function {name}(value: number) {{\n  return value + 1\n}}\n")
    if ext == ".go":
        host = root / e["host"]
        near = host if host.exists() else next(p for p in sorted(host.parent.glob("*.go")) if not p.name.endswith("_test.go"))
        body = body.replace("{}", next(l for l in near.read_text().split("\n") if l.startswith("package ")), 1)
    f.write_text(body, "utf-8")
    return {"gone": [], "want": [(name, e["path"], 5)]}


# ------------------------------------------------------------------ part 2: tools
class Tool:
    """lookup(name) -> [(path, line)] definitions; context(name) -> [(path, line, text)] printed source."""

    def pause(self):
        """Between two polls while the index catches up."""
        time.sleep(0.05)

    def __init__(self, ctx, project, tag, arm):
        self.ctx, self.dir, self.arm, self.proc, self.mcp = ctx, project, arm, None, None
        self.env = ctx.env(type(self).__name__.lower(), tag)
        self.start()

    def close(self):
        if self.mcp:
            self.mcp.close()
        if self.proc:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


class Codaris(Tool):
    def start(self):
        self.mcp = Mcp([self.ctx.codaris, "mcp"], self.dir, self.env)

    def lookup(self, name):
        r = json.loads(self.mcp.call("codaris_find_symbol", {"name": name, "limit": 32}))
        return [(h["path"], h["start_line"]) for h in r["hits"] if h["name"] == name]

    def context(self, name):
        return shown_lines("codaris", self.mcp.call("codaris_context", {"task": f"how does `{name}` work", "budget_tokens": 1000}))

    def sync(self):
        sh([self.ctx.codaris, "index"], cwd=self.dir, env=self.env)


class Codegraph(Tool):
    def start(self):
        sh([self.ctx.codegraph, "init", self.dir], env=self.env)
        self.env["CODEGRAPH_MCP_TOOLS"] = "explore,node,search"
        if self.arm == "auto":
            self.mcp = Mcp([self.ctx.codegraph, "serve", "--mcp"], self.dir, self.env)

    def lookup(self, name):
        if self.mcp:
            text = self.mcp.call("codegraph_search", {"query": name})
            hits = re.findall(r"^\*\*(\S+?)\*\* \((\w+)\)\n(\S+):(\d+)", text, re.M)
        else:
            text = sh([self.ctx.codegraph, "query", "-p", self.dir, "-j", name], env=self.env).stdout.decode()
            hits = [(n["name"], n["kind"], n["filePath"], n["startLine"]) for n in (r["node"] for r in json.loads(text))] \
                if text.lstrip().startswith("[") else []
        return [(p, int(l)) for n, k, p, l in hits if n == name and k not in ("import", "export")]

    def context(self, name):
        q = f"how does {name} work"
        text = self.mcp.call("codegraph_explore", {"query": q}) if self.mcp else \
            sh([self.ctx.codegraph, "explore", "-p", self.dir, q], env=self.env).stdout.decode("utf-8", "replace")
        return shown_lines("numbered", text)

    def sync(self):
        sh([self.ctx.codegraph, "sync", self.dir], env=self.env)

    def close(self):
        super().close()
        stop_codegraph_daemon(self.dir)


class Cbm(Tool):
    def start(self):
        self.project = re.sub(r"\W", "_", self.dir.name)
        self.mcp = Mcp([self.ctx.cbm], self.dir, self.env)
        self.sync()

    def sync(self):
        self.mcp.call("index_repository", {"repo_path": str(self.dir), "name": self.project}, 600)

    def lookup(self, name):
        r = json.loads(self.mcp.call("search_graph", {"project": self.project, "name_pattern": f"^{name}$", "format": "json"}))
        out = []
        for g in r.get("groups", []):
            for row in g["rows"]:
                d = dict(zip(r["cols"], row))
                out.append((d.get("file", g.get("file")), int(str(d["lines"]).split("-")[0])))
        return out

    def context(self, name):
        blocks = cbm_blocks(self.mcp.call, self.project, self.dir, f"how does {name} work", limit=5, want=1000)
        return [(p, s + i, l) for p, s, ls in blocks for i, l in enumerate(ls)]


class Graphify(Tool):
    def start(self):
        self.sync()
        if self.arm == "auto":
            self.proc = subprocess.Popen([str(self.ctx.graphify), "watch", "."], cwd=self.dir, env=self.env,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def sync(self):
        # --force is the documented form after edits that remove code; it is harmless otherwise
        sh([self.ctx.graphify, "update", ".", "--force"], cwd=self.dir, env=self.env)

    def lookup(self, name):
        r = sh([self.ctx.graphify, "def", name], cwd=self.dir, env=self.env, check=False)
        if r.returncode not in (0, 3, 4):
            raise RuntimeError(r.stderr.decode()[-200:])
        return [(m[1], int(m[2])) for m in re.finditer(r"^\s*(\S+?):(\d+)\s\s", r.stdout.decode(), re.M)]

    def context(self, name):
        """Nodes carry locations, no source: a function node is stale when its name is not at its line."""
        text = sh([self.ctx.graphify, "query", f"how does {name} work", "--budget", "1000"], cwd=self.dir, env=self.env,
                  check=False).stdout.decode("utf-8", "replace")
        return [(m[2], int(m[3]), "\1" + m[1]) for m in re.finditer(r"^NODE \.?(\w+)\(\) \[src=(\S+) loc=L(\d+)", text, re.M)]


class Repowise(Tool):
    def start(self):
        sh([self.ctx.repowise, "init", self.dir, "--no-prose", "--yes", "--no-editor-setup", "--no-hook", "--no-claude-md",
            "--no-agents", "--no-distill-hook", "--embedder", "mock", "--no-workspace"], env=self.env)
        self.mcp = Mcp([self.ctx.repowise, "mcp"], self.dir, self.env)
        if self.arm == "auto":
            self.log = self.dir.with_name(self.dir.name + ".watchlog")
            with open(self.log, "wb") as fh:
                self.proc = subprocess.Popen([str(self.ctx.repowise), "watch", "--index-only", "."], cwd=self.dir,
                                             env=dict(self.env, PYTHONUNBUFFERED="1"), stdout=fh, stderr=subprocess.STDOUT)

    def pause(self):
        """Its watcher counts every opened file as a change and restarts its quiet period, and each query opens
        files, so steady polling would hold the update back for ever. Wait for the watcher's report instead."""
        done = lambda: len(re.findall(rb"Elapsed|failed", self.log.read_bytes()))
        before, end = getattr(self, "reports", 0), time.monotonic() + 10
        while done() <= before and time.monotonic() < end:
            time.sleep(0.05)
        self.reports = done()

    def sync(self):
        sh([self.ctx.repowise, "update", "--index-only", "--working-tree", "."], cwd=self.dir, env=self.env)

    def lookup(self, name):
        r = json.loads(self.mcp.call("search_codebase", {"query": name, "mode": "symbol", "limit": 20}))
        return [(h["path"], h["start_line"]) for h in r["results"] if h.get("type") == "symbol" and h["name"] == name]

    def context(self, name):
        r = json.loads(self.mcp.call("search_codebase", {"query": f"how does {name} work"}))
        out = [(l["path"], l["line"], l["text"]) for l in r.get("lines", [])]
        for sid in [h["symbol_id"] for h in r["results"] if h.get("type") == "symbol"][:3]:
            text = self.mcp.call("get_symbol", {"symbol_id": sid}, soft=True)
            s = json.loads(text) if text and text.startswith("{") else {}
            for l in s.get("source", "").split("\n"):
                m = re.match(r"^\s*(\d+)\t(.*)$", l)
                if m:
                    out.append((s["file"], int(m[1]), m[2]))
        return out


class Semble(Tool):
    """Each search revalidates its cached index; there is no separate sync command."""

    def start(self):
        semble_search(self.ctx, self.dir, ["probe"], self.dir.name)

    def sync(self):
        pass

    def context(self, name):
        blocks = semble_search(self.ctx, self.dir, [f"how does {name} work"], self.dir.name)[0][:5]
        return [(p, s + i, l) for p, s, ls in blocks for i, l in enumerate(ls)]

    def lookup(self, name):
        blocks = semble_search(self.ctx, self.dir, [name], self.dir.name)[0][:10]
        rx = re.compile(ANYDEF + re.escape(name) + r"\b")
        return sorted({(p, s + i) for p, s, ls in blocks for i, l in enumerate(ls) if rx.search(l)})


WARNING = re.compile(r"⚠️[^\n]*(edited|stale|pending)|pending sync|index is (stale|behind|out of date)", re.I)
TOOL = {"codaris": Codaris, "codegraph": Codegraph, "cbm": Cbm, "graphify": Graphify, "repowise": Repowise, "semble": Semble}


def judge(tool, expect):
    """Ask for every name the edit touched and compare with the files on disk (line tolerance 2)."""
    r = {"deleted_returned": 0, "new_missed": 0, "wrong_line": 0}
    hits = {}
    if tool.mcp:
        tool.mcp.log.clear()
    for name in {n for n, _ in expect["gone"]} | {n for n, *_ in expect["want"]}:
        hits[name] = tool.lookup(name)
    for name, path in expect["gone"]:
        r["deleted_returned"] += any(path is None or p == path for p, _ in hits[name])
    for name, path, line in expect["want"]:
        at = [l for p, l in hits[name] if p == path]
        if not at:
            r["new_missed"] += 1
        elif min(abs(l - line) for l in at) > 2:
            r["wrong_line"] += 1
    r["ok"] = not any(r.values())
    # does the answer itself say that files are newer than the index?
    r["warned"] = bool(tool.mcp and any(WARNING.search(t) for t in tool.mcp.log))
    return r


def stale_count(root, shown):
    """(printed lines that differ from the file on disk now, printed lines)."""
    snap, bad, total = Snapshot(root), 0, 0
    marks = [s for s in shown if s[2].startswith("\1")]
    for path, n, text in marks:
        src = snap.lines(path)
        total += 1
        bad += not (src and any(re.search(rf"\b{text[1:]}\b", l) for l in src[max(0, n - 1):n + 2]))
    plain = [s for s in shown if not s[2].startswith("\1") and s[2].strip("\0 \t")]
    _, wrong = verify(plain, snap)
    return bad + wrong, total + len(plain)


def run_stale(ctx, split, repo, name, arm):
    plan = plan_edits(ctx, split, repo)
    slot = f"{name}-{ctx.label}" if name == "codaris" else name
    stamp = f"{STALE_VERSION}:{hashlib.sha256(json.dumps(plan, sort_keys=True).encode()).hexdigest()[:16]}"
    if name == "codaris":
        stamp += ":" + hashlib.sha256(ctx.codaris.read_bytes()).hexdigest()
    out = ctx.data(split) / repo / f"stale-{slot}-{arm}.json"
    cached = load(out)
    if cached and cached["stamp"] == stamp and not cached.get("unavailable"):
        return cached
    root = ctx.work / "stale" / f"{split}-{repo}-{slot}-{arm}"
    export_tree(ctx.corpus(split, repo), plan["head"], root)
    shutil.rmtree(ctx.work / "homes" / f"{name}-{root.name}", ignore_errors=True)
    res = {"stamp": stamp, "rows": []}
    try:
        with cpu_lock(ctx.root):
            tool = TOOL[name](ctx, root, root.name, arm)
            tool.lookup("bench_warm_up")
    except Exception as e:
        res["unavailable"] = f"{type(e).__name__}: {e}"[:300]
        store(out, res)
        return res
    if arm == "auto":
        time.sleep(12)  # let every watcher finish its first scan
    try:
        with cpu_lock(ctx.root, exclusive=arm == "auto"):
            for i, e in enumerate(plan["edits"]):
                row = {"i": i, "kind": e["kind"]}
                try:
                    if e["kind"] != "add":
                        base = tool.lookup(e["name"])
                        row["baseline"] = any(p == e["path"] for p, _ in base)
                    expect = apply_edit(root, e)
                    t0 = time.monotonic()
                    if arm == "sync":
                        tool.sync()
                        row["sync_seconds"] = round(time.monotonic() - t0, 3)
                    if isinstance(tool, Repowise) and arm == "auto":
                        tool.reports = len(re.findall(rb"Elapsed|failed", tool.log.read_bytes()))
                    probe = expect["want"][0][0] if expect["want"] else e["name"]
                    row["first"] = judge(tool, expect)
                    done = time.monotonic() - t0
                    row["first_seconds"] = round(done, 3)
                    row["stale"], row["shown"] = stale_count(root, tool.context(probe))
                    if arm == "auto":
                        state = row["first"]
                        while not state["ok"] and time.monotonic() - t0 < HEAL_LIMIT:
                            tool.pause()
                            state = judge(tool, expect)
                            done = time.monotonic() - t0
                        row["delay"] = round(done, 3) if state["ok"] else None
                        row["last"] = state
                        row["stale_after"], row["shown_after"] = stale_count(root, tool.context(probe))
                        time.sleep(0.5)
                except Exception as ex:
                    row["error"] = f"{type(ex).__name__}: {ex}"[:300]
                res["rows"].append(row)
    finally:
        with contextlib.suppress(Exception):
            tool.close()
    store(out, res)
    return res


def part2(ctx, tools):
    result = {}
    for split, repos in (("dev", STALE_DEV), ("heldout", STALE_HELD)):
        repos = [r for r in repos if not ctx.repos or r in ctx.repos]
        if not repos:
            continue
        entry = {"edits": {}, "auto": {}, "sync": {}, "unavailable": {}, "ci95": {}}
        got = {}
        for repo in repos:
            entry["edits"][repo] = dict(Counter(e["kind"] for e in plan_edits(ctx, split, repo)["edits"]))
            for name in tools:
                for arm in ("auto", "sync"):
                    t0 = time.time()
                    r = run_stale(ctx, split, repo, name, arm)
                    print(f"[stale {split}] {repo} {name} {arm}: {time.time() - t0:.1f}s"
                          + (" unavailable" if r.get("unavailable") else ""), file=sys.stderr, flush=True)
                    if r.get("unavailable"):
                        entry["unavailable"][name] = r["unavailable"]
                    else:
                        got.setdefault((name, arm), []).extend(({**x, "repo": repo} for x in r["rows"]))
        for (name, arm), rows in got.items():
            entry[arm][name] = {"pooled": summarise(rows, arm), "per_repo": {
                repo: summarise([r for r in rows if r["repo"] == repo], arm) for repo in repos}}
            if split == "dev":
                entry[arm][name]["rows"] = rows
        for arm in ("auto", "sync"):
            mine_ = {(r["repo"], r["i"]): r for r in got.get(("codaris", arm), [])}
            for name in tools:
                other = {(r["repo"], r["i"]): r for r in got.get((name, arm), [])}
                if name == "codaris" or not other or not mine_:
                    continue
                ok = lambda r: float(r.get("first", {}).get("ok", False))
                ks = sorted(set(mine_) & set(other))
                c = {"first_answer_correct": boot([ok(mine_[k]) - ok(other[k]) for k in ks], f"{split}{arm}{name}")}
                if arm == "auto":
                    cap = lambda r: HEAL_LIMIT if r.get("delay") is None else r["delay"]
                    c["delay_seconds_capped"] = boot([cap(mine_[k]) - cap(other[k]) for k in ks], f"{split}{arm}{name}d")
                entry["ci95"].setdefault(arm, {})[name] = c
        result[split] = entry
    return result


def summarise(rows, arm):
    ok = [r for r in rows if "first" in r]
    total = lambda k: sum(r["first"][k] for r in ok)
    out = {"wrong_first_but_warned": sum(r["first"]["warned"] and not r["first"]["ok"] for r in ok), "edits": len(rows), "errors": len(rows) - sum("error" not in r for r in rows),
           "baseline_missing": sum(r.get("baseline") is False for r in rows),
           "first_correct": sum(r["first"]["ok"] for r in ok), "deleted_returned": total("deleted_returned"),
           "new_missed": total("new_missed"), "wrong_line": total("wrong_line"),
           "stale_lines": sum(r.get("stale", 0) for r in ok), "lines_shown": sum(r.get("shown", 0) for r in ok)}
    if arm == "auto":
        d = sorted(r["delay"] for r in ok if r.get("delay") is not None)
        out |= {"never_correct": sum(r.get("delay") is None for r in rows),
                "delay_median": round(statistics.median(d), 3) if d else None, "delay_max": d[-1] if d else None,
                "stale_lines_after": sum(r.get("stale_after", 0) for r in ok), "lines_shown_after": sum(r.get("shown_after", 0) for r in ok)}
    else:
        s = [r["sync_seconds"] for r in ok]
        out["sync_seconds_median_shared_cpu"] = round(statistics.median(s), 3) if s else None
    return out


# ------------------------------------------------------------------ report
def report(res):
    p = print
    for split in ("dev", "heldout"):
        e = res.get("budget", {}).get(split)
        if e:
            p(f"\n## {split}: {e['questions']} questions; unavailable {list(e['unavailable'])}; errors {e['errors']}")
            for b in map(str, BUDGETS):
                p(f"-- budget {b}: file / hunk / line recall / target-file precision / tokens")
                for t, v in e["pooled"].items():
                    v = v[b]
                    p(f"   {t:18} {v['file_recall']:.3f} {v['hunk_recall']:.3f} {v['line_recall']:.3f} {v['line_precision']:.3f} "
                      f"{v['mean_tokens']:.0f} over={v['over_budget']} mismatched={v['lines_not_matching']}")
                for m in ("file_recall", "hunk_recall", "line_recall", "line_precision"):
                    c = e["codaris_minus_rival_ci95"][b][m]
                    p(f"   {m} vs best ({c['best_rival']}): {c['vs'][c['best_rival']]}")
        e = res.get("stale", {}).get(split)
        if e:
            p(f"\n## stale {split}; unavailable {list(e['unavailable'])}")
            for arm in ("auto", "sync"):
                for t, v in e[arm].items():
                    p(f"   {arm} {t:10} {v['pooled']}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=("run", "mine", "budget", "stale"))
    ap.add_argument("--root", default=os.environ.get("BENCH_ROOT"), required="BENCH_ROOT" not in os.environ)
    ap.add_argument("--codaris")
    ap.add_argument("--label", default="codaris")
    ap.add_argument("--tools", default="", help="comma list; default all. codaris is always included")
    ap.add_argument("--repos", default="", help="comma list of repositories; default all")
    ap.add_argument("--out")
    a = ap.parse_args()
    ctx = Ctx(a)
    chosen = [t for t in a.tools.split(",") if t]
    res = {"benchmark": NAME, "version": VERSION, "label": a.label, "seed": SEED, "budgets": BUDGETS}
    if a.command == "mine":
        for split, repos in (("dev", DEV), ("heldout", HELD)):
            for repo in repos:
                m = mine(ctx, split, repo)
                print(split, repo, {k: v for k, v in m.items() if k not in ("questions", "snapshot")}, len(m["questions"]))
        return
    if not ctx.codaris:
        ap.error("--codaris is required")
    res["codaris_sha256"] = hashlib.sha256(ctx.codaris.read_bytes()).hexdigest()
    if a.command in ("run", "budget"):
        res["budget"] = part1(ctx, ["codaris", *[t for t in RIVALS if not chosen or t in chosen or t.split("_")[0] in chosen]])
    if a.command in ("run", "stale"):
        res["stale"] = part2(ctx, ["codaris", *[t for t in STALE_RIVALS if not chosen or t in chosen]])
    if a.out:
        text = json.dumps(res, ensure_ascii=False, separators=(",", ":"))
        if str(ctx.root) in text:
            text = text.replace(str(ctx.root), "$BENCH_ROOT")
        Path(a.out).parent.mkdir(parents=True, exist_ok=True)
        Path(a.out).write_text(text + "\n")
    report(res)


if __name__ == "__main__":
    main()
