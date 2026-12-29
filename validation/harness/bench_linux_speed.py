#!/usr/bin/env python3
"""Linux speed and resource benchmark: codaris against installed rivals.

Sub-commands
  run      measure cells (repo x tool x part); finished cells are kept and skipped
  ab       two codaris binaries interleaved A/B, B/A, A/B ... in one go
  report   aggregate the cells (and the A/B file) into one JSON plus a text table

Parts of `run`
  cold     index from an empty state: wall time, peak RSS of the process tree, disk size
  cli      one process per query, 15 seeded ctags symbols x 3 repetitions
  mcp      one warm stdio server, same symbols x 3 rounds, warm RSS
  incr     append a new function to one file, time until a query returns it, 5 repetitions
  profile  codaris only: where the time of a cold process goes (strace, rusage)

Paths come from the command line or BENCH_ROOT. Every timed block holds an exclusive
flock on BENCH_ROOT/cpu.lock and is repeated when other processes used the CPU.
"Cold" means a new process and no tool state; file contents are in the page cache.
Per-question output of held-out repositories goes only to the sealed directory.
"""
from __future__ import annotations

import argparse
import contextlib
import ctypes
import fcntl
import hashlib
import json
import math
import os
import random
import re
import resource
import select
import shutil
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

DEV = ["requests", "ripgrep", "hono", "zod", "xstate", "fastapi", "bat", "mux"]
HELD = ["click", "pinia", "clap", "gin", "gson"]
LANG = {"requests": "py", "fastapi": "py", "click": "py", "ripgrep": "rs", "bat": "rs", "clap": "rs",
        "hono": "ts", "zod": "ts", "xstate": "ts", "pinia": "ts", "mux": "go", "gin": "go", "gson": "java"}
KINDS = {"function", "method", "class", "struct", "interface", "enum", "typedef", "alias", "func", "type",
         "methodSpec", "generator"}  # plus "member" in Python, where it is a method; elsewhere it is a field
N_SYMBOLS, CLI_REPS, MCP_ROUNDS, INCR_REPS, COLD_REPS = 15, 3, 3, 5, 3
FOREIGN_LIMIT = 0.25  # CPU cores used by others, averaged over the block
MAX_TRIES = 4
TICK = os.sysconf("SC_CLK_TCK")
SEED = 20261229


# ---------------------------------------------------------------- processes

def become_subreaper():
    """Detached daemons reparent to us, so they can be measured and stopped."""
    ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0)


def stat_fields(pid):
    try:
        with open(f"/proc/{pid}/stat") as fh:
            return fh.read().rsplit(")", 1)[1].split()
    except OSError:
        return None


def children(pid):
    out = []
    try:
        for tid in os.listdir(f"/proc/{pid}/task"):
            with contextlib.suppress(OSError), open(f"/proc/{pid}/task/{tid}/children") as fh:
                out += [int(x) for x in fh.read().split()]
    except OSError:
        pass
    return out


def descendants():
    todo, seen = children(os.getpid()), []
    while todo:
        p = todo.pop()
        if p not in seen:
            seen.append(p)
            todo += children(p)
    return seen


def reap(own=()):
    for p in children(os.getpid()):
        if p in own:
            continue
        s = stat_fields(p)
        if s and s[0] == "Z":
            with contextlib.suppress(OSError):
                os.waitpid(p, 0)


def quiesce(timeout=4.0):
    """Wait until no helper process of the last command is left."""
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        reap()
        if not descendants():
            return True
        time.sleep(0.01)
    return False


def kill_all():
    for sig in (signal.SIGTERM, signal.SIGKILL):
        for p in descendants():
            with contextlib.suppress(OSError):
                os.kill(p, sig)
        if quiesce(3.0):
            return
    raise RuntimeError("could not stop helper processes")


def mem_kb(pid, key, name="status"):
    try:
        with open(f"/proc/{pid}/{name}") as fh:
            for line in fh:
                if line.startswith(key):
                    return int(line.split()[1])
    except (OSError, ValueError):
        pass
    return 0


class Sampler(threading.Thread):
    """Peak of the summed RSS of all descendants (and the largest single VmHWM)."""

    def __init__(self, interval=0.002):
        super().__init__(daemon=True)
        self.interval, self.go = interval, True
        self.peak_sum = self.peak_one = self.samples = 0

    def run(self):
        while self.go:
            pids = descendants()
            self.peak_sum = max(self.peak_sum, sum(mem_kb(p, "VmRSS:") for p in pids))
            self.peak_one = max([self.peak_one] + [mem_kb(p, "VmHWM:") for p in pids])
            self.samples += 1
            time.sleep(self.interval)


def run_cmd(cmd, cwd, env, timeout=300):
    """One process, from spawn to exit with all output read."""
    r0 = resource.getrusage(resource.RUSAGE_CHILDREN)
    t0 = time.perf_counter()
    p = subprocess.Popen([str(c) for c in cmd], cwd=str(cwd), env=env, stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    timed_out = False
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        p.kill()
        timed_out = True
        try:
            out, err = p.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            out, err = b"", b"timeout"
    ms = (time.perf_counter() - t0) * 1000
    r1 = resource.getrusage(resource.RUSAGE_CHILDREN)
    return {"ms": ms, "rc": None if timed_out else p.returncode, "timeout": timed_out,
            "out": out.decode("utf-8", "replace"), "err": err.decode("utf-8", "replace"),
            "user_ms": (r1.ru_utime - r0.ru_utime) * 1000,
            "sys_ms": (r1.ru_stime - r0.ru_stime) * 1000}


# ---------------------------------------------------------------- lock and foreign load

def busy_ticks():
    with open("/proc/stat") as fh:
        v = [int(x) for x in fh.readline().split()[1:]]
    return v[0] + v[1] + v[2] + v[5] + v[6], v[7]  # user nice system irq softirq ; steal


def own_ticks():
    t = os.times()
    total = (t.user + t.system + t.children_user + t.children_system) * TICK
    for p in descendants():
        s = stat_fields(p)
        if s:
            total += sum(int(x) for x in s[11:15])
    return total


class Locked:
    """Exclusive use of the machine. One hold covers consecutive blocks for up to HOLD seconds."""
    HOLD, GUARD, TICK_NOISE = 45.0, 0.15, 2

    def __init__(self, path, limit=FOREIGN_LIMIT):
        self.path, self.limit = Path(path), limit
        self.gate = self.path.with_suffix(".gate")  # turnstile: new shared holders queue behind us
        self.files, self.since = None, 0.0

    def acquire(self):
        if self.files:
            return
        self.files = [open(self.gate, "a"), open(self.path, "a")]
        for fh in self.files:
            fcntl.flock(fh, fcntl.LOCK_EX)
        self.since = time.monotonic()

    def release(self):
        for fh in reversed(self.files or []):
            fh.close()
        self.files = None

    def release_if_old(self):
        if self.files and time.monotonic() - self.since > self.HOLD:
            self.release()
            time.sleep(0.5)  # let the queue move

    def once(self, fn):
        load0 = os.getloadavg()[0]
        b0, s0 = busy_ticks()
        o0, t0 = own_ticks(), time.perf_counter()
        time.sleep(self.GUARD)  # a quiet margin on both sides shows other load even for short blocks
        t1 = time.perf_counter()
        value = fn()
        t2 = time.perf_counter()
        time.sleep(self.GUARD)
        wall = time.perf_counter() - t0
        o1 = own_ticks()
        b1, s1 = busy_ticks()
        foreign = max(0.0, (b1 - b0 - (o1 - o0) - self.TICK_NOISE) / TICK / wall)
        return value, {"load_before": round(load0, 2), "load_after": round(os.getloadavg()[0], 2),
                       "foreign_cores": round(foreign, 3), "steal_cores": round((s1 - s0) / TICK / wall, 3),
                       "block_s": round(t2 - t1, 2)}

    def measure(self, fn, label="", prepare=None):
        """Run fn under the exclusive lock; repeat while foreign CPU use is above the limit."""
        best = None
        for attempt in range(1, MAX_TRIES + 1):
            self.release_if_old()
            self.acquire()
            if prepare:  # every attempt starts from the same state
                prepare()
            value, env = self.once(fn)
            env["attempt"] = attempt
            if best is None or env["foreign_cores"] < best[1]["foreign_cores"]:
                best = (value, env)
            if env["foreign_cores"] <= self.limit:
                break
            print(f"    foreign load {env['foreign_cores']:.2f} cores, repeat {label}", flush=True)
            time.sleep(1)
        best[1]["contaminated"] = best[1]["foreign_cores"] > self.limit
        return best


# ---------------------------------------------------------------- MCP client

class Mcp:
    def __init__(self, cmd, cwd, env):
        self.t_spawn = time.perf_counter()
        self.p = subprocess.Popen([str(c) for c in cmd], cwd=str(cwd), env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.buf, self.n = b"", 0
        r = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": "bench", "version": "1"}}, 60)
        self.init_ms = (time.perf_counter() - self.t_spawn) * 1000
        if "result" not in r:
            raise RuntimeError(f"initialize failed: {str(r)[:200]}")
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, obj):
        self.p.stdin.write((json.dumps(obj) + "\n").encode())
        self.p.stdin.flush()

    def line(self, end):
        fd = self.p.stdout.fileno()
        while b"\n" not in self.buf:
            left = end - time.perf_counter()
            if left <= 0 or not select.select([fd], [], [], left)[0]:
                raise TimeoutError("no MCP answer")
            chunk = os.read(fd, 1 << 20)
            if not chunk:
                raise RuntimeError("MCP server closed its output")
            self.buf += chunk
        one, self.buf = self.buf.split(b"\n", 1)
        return one

    def request(self, method, params, timeout=60):
        self.n += 1
        self.send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        end = time.perf_counter() + timeout
        while True:
            msg = json.loads(self.line(end))
            if msg.get("id") == self.n and "method" not in msg:
                return msg
            if "id" in msg and "method" in msg:
                self.send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "unsupported"}})

    def call(self, name, args, timeout=60):
        """(milliseconds, text, is_error)"""
        t0 = time.perf_counter()
        r = self.request("tools/call", {"name": name, "arguments": args}, timeout)
        ms = (time.perf_counter() - t0) * 1000
        res = r.get("result")
        if res is None:
            return ms, json.dumps(r)[:500], True
        text = "\n".join(c.get("text", "") for c in res.get("content", []))
        return ms, text, bool(res.get("isError"))

    def close(self):
        with contextlib.suppress(OSError):
            self.p.stdin.close()
        try:
            self.p.wait(5)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.p.stdout.close()


# ---------------------------------------------------------------- tools

def has_line(text, *needles):
    return any(all(n in line for n in needles) for line in text.splitlines())


def norm(path):
    return path[2:] if path.startswith("./") else path


class Tool:
    """One tool on one private copy of one repository."""
    parts = ("cold", "cli", "mcp", "incr")
    rival = True

    def __init__(self, ctx, repo, key=None):
        self.ctx, self.repo = ctx, repo
        self.key = key or self.name
        self.base = ctx.state / "w" / repo / self.key
        self.src = self.base / "src"
        self.home = self.base / "home"
        self.lang = LANG[repo]

    def env(self):
        keep = {k: os.environ[k] for k in ("PATH", "LANG", "TERM") if k in os.environ}
        return {**keep, "HOME": str(self.home), "XDG_CACHE_HOME": str(self.home / "cache"),
                "XDG_DATA_HOME": str(self.home / "data"), "XDG_CONFIG_HOME": str(self.home / "config"),
                "DO_NOT_TRACK": "1", "CODEGRAPH_TELEMETRY": "0", "REPOWISE_TELEMETRY_DISABLED": "1",
                "HF_HUB_OFFLINE": "1", **self.extra_env()}

    def extra_env(self):
        return {}

    def unavailable(self):
        return None

    def checkout(self):
        if self.src.exists():
            return
        self.base.mkdir(parents=True, exist_ok=True)
        shutil.copytree(self.ctx.corpus(self.repo), self.src, symlinks=True)

    def state_dirs(self):
        return [self.home]

    def clean(self):
        kill_all()
        for d in self.state_dirs():
            if d.exists():
                shutil.rmtree(d)
        self.home.mkdir(parents=True, exist_ok=True)

    def warm_pages(self):
        for f in self.src.rglob("*"):
            if f.is_file() and not f.is_symlink():
                f.read_bytes()
        os.sync()  # no write-back of the fresh copy during the measurement

    def disk_kb(self):
        total = 0
        for d in self.state_dirs():
            for f in d.rglob("*") if d.exists() else ():
                if f.is_file() and not f.is_symlink():
                    total += f.stat().st_blocks * 512
        return total / 1024

    def index_ok(self, r):
        return r["rc"] == 0

    def index(self):
        return run_cmd(self.index_cmd(), self.src, self.env(), 600)

    def ensure_index(self):
        self.checkout()
        mark = self.base / "indexed"
        if not mark.exists():
            self.clean()
            r = self.index()
            if not self.index_ok(r):
                raise RuntimeError(f"index failed: {r['rc']} {r['err'][-300:]}")
            quiesce()
            mark.write_text("1")

    # CLI: dict op -> command; hit(op, output, symbol, files)
    def cli_ops(self, sym):
        return {}

    def before_cli(self):
        pass

    def after_cli(self):
        pass

    def warm_cli(self):
        """True when a daemon has to stay alive between CLI calls."""
        return False

    def hit(self, op, text, sym, files):
        return any(has_line(text, f) for f in files)

    # incremental, CLI way
    def incr_cmds(self, sym):
        return []

    def found(self, text, sym, path):
        return has_line(text, sym, path)


class Codaris(Tool):
    name, rival = "codaris", False

    def __init__(self, ctx, repo, binary=None, key=None):
        super().__init__(ctx, repo, key or f"codaris-{ctx.label}")
        self.bin = binary or ctx.codaris

    def index_cmd(self):
        return [self.bin, "index"]

    def cli_ops(self, sym):
        return {"codaris search": [self.bin, "search", sym], "codaris find-symbol": [self.bin, "find-symbol", sym]}

    def hit(self, op, text, sym, files):
        if "find-symbol" in op or "find_symbol" in op:
            return any(has_line(text, f, sym) for f in files)
        return any(f in text for f in files)

    def mcp_cmd(self):
        return [self.bin, "mcp"]

    def mcp_ops(self, sym):
        return {"codaris mcp find_symbol": ("codaris_find_symbol", {"name": sym, "limit": 10}),
                "codaris mcp search": ("codaris_search", {"query": sym, "limit": 10}),
                "codaris mcp rank": ("codaris_rank", {"query": sym, "limit": 10}),
                "codaris mcp context": ("codaris_context", {"task": f"where is `{sym}` defined and who calls it",
                                                            "budget_tokens": 2000})}

    def incr_cmds(self, sym):
        return [[self.bin, "find-symbol", sym]]

    def incr_mcp(self, sym):
        return [("codaris_find_symbol", {"name": sym, "limit": 10})]


class Codegraph(Tool):
    name = "codegraph"

    @property
    def bin(self):
        return self.ctx.tools / "npm/node_modules/@colbymchenry/codegraph-linux-x64/bin/codegraph"

    def extra_env(self):
        return {"CODEGRAPH_MCP_TOOLS": "explore,search,node"}

    def state_dirs(self):
        return [self.home, self.src / ".codegraph"]

    def disk_kb(self):
        return sum(f.stat().st_blocks * 512 for f in (self.src / ".codegraph").rglob("*") if f.is_file()) / 1024

    def index_cmd(self):
        return [self.bin, "init", "-y", self.src]

    def cli_ops(self, sym):
        return {"codegraph query": [self.bin, "query", "-l", "10", "-p", self.src, sym]}

    def mcp_cmd(self):
        return [self.bin, "serve", "--mcp", "--path", self.src]

    def mcp_ops(self, sym):
        return {"codegraph mcp search": ("codegraph_search", {"query": sym, "limit": 10}),
                "codegraph mcp explore": ("codegraph_explore", {"query": sym})}

    def incr_cmds(self, sym):
        return [[self.bin, "sync", "-q", self.src], [self.bin, "query", "-j", "-l", "10", "-p", self.src, sym]]

    def incr_mcp(self, sym):  # passive: its file watcher has to notice the edit
        return [("codegraph_search", {"query": sym, "limit": 10})]

    def found(self, text, sym, path):
        if '"node"' in text:
            return f'"name": "{sym}"' in text and f'"filePath": "{path}"' in text
        return f"**{sym}**" in text and has_line(text, path + ":")


class Cbm(Tool):
    """codebase-memory-mcp, one-shot CLI: every call starts and stops a helper daemon."""
    name = "cbm"

    @property
    def bin(self):
        return self.ctx.tools / "cbmhome/.cache/codebase-memory-mcp/0.13.0/codebase-memory-mcp"

    def extra_env(self):
        return {"CBM_CACHE_DIR": str(self.home / "cbm"), "CBM_RUNTIME_DIR": str(self.rt)}

    @property
    def rt(self):  # short path: it holds a unix socket
        d = self.ctx.state / "rt" / hashlib.sha1(str(self.base).encode()).hexdigest()[:8]
        d.mkdir(parents=True, exist_ok=True)
        return d

    @property
    def project(self):
        return "bench_" + self.repo

    def clean(self):
        super().clean()
        shutil.rmtree(self.rt, ignore_errors=True)
        (self.home / "cbm").mkdir()

    def index_cmd(self):
        return [self.bin, "cli", "index_repository", "--repo-path", self.src, "--name", self.project]

    def index_ok(self, r):
        return r["rc"] == 0 and '"status":"indexed"' in r["out"]

    def disk_kb(self):
        return sum(f.stat().st_blocks * 512 for f in (self.home / "cbm").rglob("*") if f.is_file()) / 1024

    def cli_ops(self, sym):
        return {f"{self.name} search_graph": [self.bin, "cli", "search_graph", "--project", self.project,
                                              "--name-pattern", f"^{re.escape(sym)}$"]}

    def mcp_cmd(self):
        return [self.bin]

    def mcp_ops(self, sym):
        return {"cbm mcp search_graph name": ("search_graph", {"project": self.project,
                                                               "name_pattern": f"^{re.escape(sym)}$"}),
                "cbm mcp search_graph query": ("search_graph", {"project": self.project, "query": sym, "limit": 10}),
                "cbm mcp search_code": ("search_code", {"project": self.project, "pattern": sym})}

    def incr_cmds(self, sym):
        return [self.index_cmd(), self.cli_ops(sym)[f"{self.name} search_graph"]]

    def incr_mcp(self, sym):  # explicit re-index inside the warm session, its documented tool for this
        return [("index_repository", {"repo_path": str(self.src), "name": self.project}),
                ("search_graph", {"project": self.project, "name_pattern": f"^{sym}$"})]

    def found(self, text, sym, path):
        return re.search(rf"\.{sym} \w+ {re.escape(path)} ", text) is not None


class CbmDaemon(Cbm):
    """The same CLI with the documented `daemon start` kept warm."""
    name = "cbm-daemon"
    parts = ("cold", "cli", "incr")

    def start(self):
        r = run_cmd([self.bin, "daemon", "start"], self.src, self.env(), 60)
        if r["rc"] != 0:
            raise RuntimeError("daemon start failed: " + (r["out"] + r["err"])[-300:])
        time.sleep(0.5)

    before_cli = start

    def warm_cli(self):
        return True

    def after_cli(self):
        run_cmd([self.bin, "daemon", "stop"], self.src, self.env(), 60)
        if not quiesce(5):
            kill_all()

    mcp_cmd = None


class Rg(Tool):
    name, parts = "rg", ("cli", "incr")

    def ensure_index(self):
        self.checkout()

    def cli_ops(self, sym):
        return {"rg": ["rg", "-n", "-w", "-F", sym, "."]}

    def incr_cmds(self, sym):
        return list(self.cli_ops(sym).values())


class GitGrep(Rg):
    name = "git-grep"

    def cli_ops(self, sym):
        return {"git grep": ["git", "grep", "-n", "-w", "-F", sym]}


class AstGrep(Rg):
    name = "ast-grep"
    RULES = {"py": [("Python", ["identifier"])],
             "rs": [("Rust", ["identifier", "type_identifier", "field_identifier"])],
             "go": [("Go", ["identifier", "type_identifier", "field_identifier"])],
             "java": [("Java", ["identifier", "type_identifier"])],
             "ts": [(lang, ["identifier", "type_identifier", "property_identifier"]) for lang in ("TypeScript", "Tsx")]
             + [("JavaScript", ["identifier", "property_identifier"])]}

    def cli_ops(self, sym):
        docs = [json.dumps({"id": f"r{i}", "language": lang, "severity": "info",
                            "rule": {"any": [{"kind": k} for k in kinds], "regex": f"^{re.escape(sym)}$"}})
                for i, (lang, kinds) in enumerate(self.RULES[self.lang])]
        return {"ast-grep": [self.ctx.tools / "npm/node_modules/.bin/ast-grep", "scan", "--inline-rules",
                             "\n---\n".join(docs), "--json=stream", "."]}

    def found(self, text, sym, path):
        return has_line(text, sym, path)


class Repowise(Tool):
    name, parts = "repowise", ("cold",)

    def state_dirs(self):
        return [self.home, self.src / ".repowise"]

    def disk_kb(self):
        return sum(f.stat().st_blocks * 512 for f in (self.src / ".repowise").rglob("*") if f.is_file()) / 1024

    def index_cmd(self):
        return [self.ctx.tools / "repowise/bin/repowise", "init", self.src, "--mode", "fast", "-y", "--no-prose",
                "--no-editor-setup", "--no-hook", "--no-claude-md", "--no-workspace"]

    def index_ok(self, r):
        # exit 2 = "finished with gaps" (a warning in one step); the index is complete and usable
        return r["rc"] in (0, 2) and (self.src / ".repowise/wiki.db").exists()


class Graphify(Tool):
    name, parts = "graphify", ("cold",)

    def state_dirs(self):
        return [self.home, self.src / "graphify-out"]

    def disk_kb(self):
        return sum(f.stat().st_blocks * 512 for f in (self.src / "graphify-out").rglob("*") if f.is_file()) / 1024

    def index_cmd(self):
        return [self.ctx.tools / "graphify/bin/graphify", "extract", self.src, "--code-only"]

    def index_ok(self, r):
        return r["rc"] == 0 and (self.src / "graphify-out/graph.json").exists()


class Semble(Tool):
    """Needs two models locally: --semble-model and --semble-sparse-model, or a filled Hugging Face
    cache (--hf-home). Nothing is downloaded during a measurement."""
    name = "semble"

    def extra_env(self):
        env = {"SEMBLE_CACHE_LOCATION": str(self.home / "semble")}
        if self.ctx.semble_model:
            env["SEMBLE_MODEL_NAME"] = str(self.ctx.semble_model)
        if self.ctx.semble_sparse_model:
            env["SEMBLE_SPARSE_MODEL_NAME"] = str(self.ctx.semble_sparse_model)
        if self.ctx.hf_home:
            env["HF_HOME"] = str(self.ctx.hf_home)
        return env

    @property
    def bin(self):
        return self.ctx.semble_bin or self.ctx.tools / "semble/bin/semble"  # needs the extra semble[mcp]

    def unavailable(self):
        local = [m for m in (self.ctx.semble_model, self.ctx.semble_sparse_model) if m and Path(m).is_dir()]
        cached = list(Path(self.ctx.hf_home).glob("hub/models--*")) if self.ctx.hf_home else []
        if len(local) + len(cached) >= 2:
            return None
        return "needs its dense and its sparse model locally; their host is not reachable"

    def index_cmd(self):  # no index command: the first search builds and stores the index
        return [self.bin, "search", "main", self.src]

    def cli_ops(self, sym):
        return {"semble search": [self.bin, "search", "-k", "10", sym, self.src]}

    def mcp_cmd(self):
        return [self.bin]

    def mcp_ops(self, sym):
        return {"semble mcp search": ("search", {"query": sym, "repo": str(self.src), "top_k": 10})}

    def hit(self, op, text, sym, files):
        return any(f in text for f in files)

    def incr_cmds(self, sym):
        return list(self.cli_ops(sym).values())

    def incr_mcp(self, sym):
        return list(self.mcp_ops(sym).values())

    def found(self, text, sym, path):  # one JSON document
        return path in text and re.search(rf"\b{sym}\(|class {sym}\b", text) is not None


TOOLS = {t.name: t for t in (Codaris, Codegraph, Cbm, CbmDaemon, Rg, GitGrep, AstGrep, Repowise, Graphify, Semble)}


# ---------------------------------------------------------------- context, symbols, edits

class Ctx:
    def __init__(self, a):
        self.root = Path(a.bench_root).resolve()
        self.state = Path(a.state).resolve() if a.state else self.root / "state/speed"
        self.sealed = Path(a.sealed).resolve() if a.sealed else self.root / "sealed/speed"
        self.tools = self.root / "tools"
        self.codaris = Path(a.codaris).resolve() if getattr(a, "codaris", None) else None
        self.label = getattr(a, "label", None)
        self.semble_model = getattr(a, "semble_model", None)
        self.semble_bin = getattr(a, "semble_bin", None)
        self.semble_sparse_model = getattr(a, "semble_sparse_model", None)
        self.hf_home = getattr(a, "hf_home", None)
        self.lock = Locked(a.lock or self.root / "cpu.lock", a.max_foreign)

    def corpus(self, repo):
        return self.root / ("repos" if repo in DEV else "heldout") / repo

    def cell(self, repo, tool, part):
        base = self.state / "cells" if repo in DEV else self.sealed / "cells"
        return base / repo / f"{tool}.{part}.json"

    def save(self, repo, tool, part, data):
        path = self.cell(repo, tool, part)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(data, indent=1))


def is_test(path):
    return re.search(r"(^|[/_.\-])(tests?|specs?|testing|fixtures?|examples?|bench\w*|docs?|docs_src|mocks?|scripts?)([/_.\-]|$)",
                     path.lower()) is not None


def source_ext(repo):
    return {"py": (".py",), "rs": (".rs",), "ts": (".ts", ".tsx"), "go": (".go",), "java": (".java",)}[LANG[repo]]


def tracked(ctx, repo):
    out = subprocess.run(["git", "-C", str(ctx.corpus(repo)), "ls-files"], capture_output=True, text=True, check=True)
    return out.stdout.splitlines()


def symbols(ctx, repo, count=N_SYMBOLS):
    """Seeded sample of definitions found by ctags: (name, files that define it)."""
    files = [f for f in tracked(ctx, repo) if f.endswith(source_ext(repo))]
    r = subprocess.run(["ctags", "-L", "-", "--output-format=json", "-f", "-"], input="\n".join(files),
                       cwd=str(ctx.corpus(repo)), capture_output=True, text=True, check=True)
    where, plain = {}, set()
    for line in r.stdout.splitlines():
        d = json.loads(line)
        if d.get("kind") not in (KINDS | {"member"} if LANG[repo] == "py" else KINDS) or not re.fullmatch(r"[A-Za-z_]\w{4,}", d["name"]):
            continue
        where.setdefault(d["name"], set()).add(d["path"])
        if not is_test(d["path"]):
            plain.add(d["name"])
    pool = sorted(n for n in plain if len(where[n]) <= 3 and not n.startswith("__"))
    picked = random.Random(f"{SEED}-{repo}").sample(pool, min(count + 1, len(pool)))
    return [(n, sorted(where[n])) for n in picked]  # the last one is the warm-up query


def edit_target(ctx, repo):
    pool = []
    for f in tracked(ctx, repo):
        p = ctx.corpus(repo) / f
        if f.endswith(source_ext(repo)) and not is_test(f) and not f.endswith(".d.ts") and p.is_file() \
                and 500 <= p.stat().st_size <= 30000:
            pool.append(f)
    return random.Random(f"{SEED}-edit-{repo}").choice(sorted(pool))


def probe(lang, name):
    return {"py": f"\n\ndef {name}(value):\n    return value + 1\n",
            "rs": f"\n\npub fn {name}(value: u32) -> u32 {{\n    value + 1\n}}\n",
            "ts": f"\n\nexport function {name}(value: number): number {{\n  return value + 1;\n}}\n",
            "go": f"\n\nfunc {name}(value int) int {{\n\treturn value + 1\n}}\n",
            "java": f"\n\nclass {name} {{\n  int next(int value) {{\n    return value + 1;\n  }}\n}}\n"}[lang]


def probe_name(repo, tag, i):
    return "Zq" + hashlib.sha1(f"{SEED}{repo}{tag}{i}".encode()).hexdigest()[:8] + "Probe"


# ---------------------------------------------------------------- parts

def rounded(r):
    return {k: round(r[k], 3) for k in ("ms", "user_ms", "sys_ms")}


def part_cold(ctx, tool, syms):
    tool.checkout()
    (tool.base / "indexed").unlink(missing_ok=True)
    tool.warm_pages()
    runs, rss = [], []
    daemon = tool.warm_cli()

    def once(sample):
        def fresh():
            if daemon and tool.base.exists():
                tool.after_cli()
            tool.clean()
            if daemon:
                tool.before_cli()

        def timed():
            s = Sampler() if sample else None
            if s:
                s.start()
            r = tool.index()
            if s:
                s.go = False
                s.join()
            return r, s
        (r, s), env = ctx.lock.measure(timed, f"{tool.repo}/{tool.key} cold", fresh)
        disk = tool.disk_kb()
        if daemon:
            tool.after_cli()
        quiesce()
        ok = tool.index_ok(r)
        row = {**rounded(r), "ok": ok, "rc": r["rc"], "timeout": r["timeout"], "disk_kb": round(tool.disk_kb() or disk, 1),
               "env": env}
        if not ok:
            row["error"] = (r["err"] or r["out"])[-400:]
        if s:
            row.update(peak_sum_kb=s.peak_sum, peak_one_kb=s.peak_one, samples=s.samples)
        return row

    for _ in range(COLD_REPS):
        runs.append(once(False))
        if not runs[-1]["ok"]:
            break
    if all(r["ok"] for r in runs):
        for _ in range(COLD_REPS if runs[0]["ms"] < 15000 else 1):
            rss.append(once(True))
        (tool.base / "indexed").write_text("1")
    return {"runs": runs, "rss_runs": rss}


def part_cli(ctx, tool, syms):
    tool.ensure_index()
    warm, qs = syms[-1], syms[:-1]
    rows, envs = [], []
    for rep in range(CLI_REPS):
        def block():
            out = []
            if tool.warm_cli():
                tool.before_cli()
            for cmd in tool.cli_ops(warm[0]).values():
                run_cmd(cmd, tool.src, tool.env(), 120)
            for sym, files in qs:
                for op, cmd in tool.cli_ops(sym).items():
                    if not tool.warm_cli():
                        quiesce()
                    r = run_cmd(cmd, tool.src, tool.env(), 120)
                    # rg, git grep use exit 1 for "nothing found"
                    err = r["timeout"] or r["rc"] not in (0, 1)
                    row = {"op": op, "sym": sym, "rep": rep, **rounded(r), "err": err,
                           "hit": not err and tool.hit(op, r["out"], sym, files), "bytes": len(r["out"])}
                    if err:
                        row["error"] = r["err"][-200:]
                    if rep == 0:
                        row["answer"] = r["out"].replace(str(tool.src) + "/", "")[:300]
                    out.append(row)
            if tool.warm_cli():
                tool.after_cli()
            return out
        out, env = ctx.lock.measure(block, f"{tool.repo}/{tool.key} cli")
        rows += out
        envs.append(env)
    return {"rows": rows, "truth": dict(qs), "env": envs}


def tree_memory():
    pids = descendants()
    return {"rss_kb": sum(mem_kb(p, "VmRSS:") for p in pids),
            "pss_kb": sum(mem_kb(p, "Pss:", "smaps_rollup") for p in pids), "processes": len(pids)}


def part_mcp(ctx, tool, syms):
    tool.ensure_index()
    warm, qs = syms[-1], syms[:-1]

    def block():
        kill_all()
        t0 = time.perf_counter()
        m = Mcp(tool.mcp_cmd(), tool.src, tool.env())
        first = next(iter(tool.mcp_ops(warm[0]).values()))
        m.call(*first)
        res = {"init_ms": round(m.init_ms, 2), "first_answer_ms": round((time.perf_counter() - t0) * 1000, 2)}
        for name, args in tool.mcp_ops(warm[0]).values():
            m.call(name, args)
        rows = []
        for rep in range(MCP_ROUNDS):
            for sym, files in qs:
                for op, (name, args) in tool.mcp_ops(sym).items():
                    try:
                        ms, text, err = m.call(name, args)
                    except TimeoutError:
                        ms, text, err = 60000.0, "timeout", True
                    row = {"op": op, "sym": sym, "rep": rep, "ms": round(ms, 3), "err": err,
                           "hit": not err and tool.hit(op, text, sym, files), "bytes": len(text)}
                    if rep == 0:
                        row["answer"] = text.replace(str(tool.src) + "/", "")[:300]
                    rows.append(row)
        time.sleep(0.3)
        res.update(rows=rows, memory=tree_memory())
        m.close()
        kill_all()
        return res

    res, env = ctx.lock.measure(block, f"{tool.repo}/{tool.key} mcp")
    return {**res, "truth": dict(qs), "env": [env]}


def append_probe(tool, target, name):
    with open(tool.src / target, "a", encoding="utf-8") as fh:
        fh.write(probe(tool.lang, name))
    return time.perf_counter()


def incr_cli_once(tool, target, name, timeout=60):
    t0 = append_probe(tool, target, name)
    polls = 0
    while True:
        text = ""
        for cmd in tool.incr_cmds(name):
            r = run_cmd(cmd, tool.src, tool.env(), 120)
            text = r["out"]
        polls += 1
        ms = (time.perf_counter() - t0) * 1000
        ok = tool.found(text, name, target)
        if ok or ms > timeout * 1000:
            return {"ms": round(ms, 3), "found": ok, "asked": polls}


def incr_mcp_once(tool, m, target, name, timeout=60):
    t0 = append_probe(tool, target, name)
    polls = 0
    while True:
        text = ""
        for call in tool.incr_mcp(name):
            _, text, _ = m.call(*call, timeout=120)
        polls += 1
        ms = (time.perf_counter() - t0) * 1000
        ok = tool.found(text, name, target)
        if ok or ms > timeout * 1000:
            return {"ms": round(ms, 3), "found": ok, "asked": polls}
        time.sleep(0.005)


def restore(ctx, tool, target):
    shutil.copy2(ctx.corpus(tool.repo) / target, tool.src / target)


def part_incr(ctx, tool, syms):
    tool.ensure_index()
    target = edit_target(ctx, tool.repo)
    out = {"target": target, "env": []}

    def block_cli():
        restore(ctx, tool, target)
        if tool.warm_cli():
            tool.before_cli()
        for cmd in tool.incr_cmds(syms[-1][0]):
            run_cmd(cmd, tool.src, tool.env(), 120)
        rows = []
        for i in range(INCR_REPS):
            if not tool.warm_cli():
                quiesce()
            rows.append(incr_cli_once(tool, target, probe_name(tool.repo, "cli", i)))
        if tool.warm_cli():
            tool.after_cli()
        quiesce()
        return rows

    def block_mcp():
        kill_all()
        restore(ctx, tool, target)
        m = Mcp(tool.mcp_cmd(), tool.src, tool.env())
        for call in tool.incr_mcp(syms[-1][0]):
            m.call(*call, timeout=120)
        time.sleep(1.0)
        rows = []
        for i in range(INCR_REPS):
            rows.append(incr_mcp_once(tool, m, target, probe_name(tool.repo, "mcp", i)))
            time.sleep(0.3)
        m.close()
        kill_all()
        return rows

    out["cli"], env = ctx.lock.measure(block_cli, f"{tool.repo}/{tool.key} incr cli")
    out["env"].append(env)
    if "mcp" in tool.parts:
        out["mcp"], env = ctx.lock.measure(block_mcp, f"{tool.repo}/{tool.key} incr mcp")
        out["env"].append(env)
    restore(ctx, tool, target)
    (tool.base / "indexed").unlink(missing_ok=True)
    return out


def part_profile(ctx, tool, syms):
    """Cold process of codaris from outside: rusage of plain runs, then syscall counts under strace."""
    tool.ensure_index()
    sym = syms[0][0]
    cmds = {"spawn floor (true)": ["true"], "version": [tool.bin, "version"],
            "find-symbol": [tool.bin, "find-symbol", sym], "search": [tool.bin, "search", sym],
            "find-symbol 1 core": ["taskset", "-c", "1", tool.bin, "find-symbol", sym]}

    def plain():
        rows = {k: [] for k in cmds}
        for _ in range(20):
            for k, c in cmds.items():
                rows[k].append(rounded(run_cmd(c, tool.src, tool.env())))
        return rows

    rows, env = ctx.lock.measure(plain, f"{tool.repo} profile")
    res = {"plain": {k: {f: round(statistics.median(r[f] for r in v), 3) for f in ("ms", "user_ms", "sys_ms")}
                     for k, v in rows.items()}, "env": [env], "strace": {}}
    res["mean_cpu"] = {k: {f: round(statistics.fmean(r[f] for r in v), 2) for f in ("user_ms", "sys_ms")}
                       for k, v in rows.items()}
    log = tool.base / "strace.txt"
    for op in ("find-symbol", "search"):
        subprocess.run(["strace", "-f", "-ttt", "-s", "0", "-y", "-o", log, *cmds[op]], cwd=tool.src, env=tool.env(),
                       stdin=subprocess.DEVNULL, capture_output=True)
        count, first, last, files, read, verify = {}, None, None, set(), 0, None
        lines = log.read_text(errors="replace").splitlines()
        start, end = float(lines[0].split()[1]), float(lines[-1].split()[1])
        src = str(tool.src) + "/"
        for line in lines:
            m = re.match(r"\d+\s+([\d.]+) (\w+)\(", line)
            if not m:
                continue
            count[m[2]] = count.get(m[2], 0) + 1
            if m[2] == "openat" and src in line and "O_DIRECTORY" not in line and " ENOENT" not in line \
                    and not re.search(r"ignore\W|/\.git/", line):
                verify = verify or float(m[1])  # first source file opened: the walk is over, hits are checked
            if src in line and m[2] in ("getdents64", "statx") and not verify:
                first = first or float(m[1])
                last = float(m[1])
            if m[2] == "openat" and "O_DIRECTORY" not in line:
                f = re.search(r'= \d+<(' + re.escape(src) + r'[^>]*)>', line)
                if f:
                    files.add(f[1])
            if m[2] == "read" and src in line:
                n = re.search(r"= (\d+)$", line)
                read += int(n[1]) if n else 0
        total = max(end - start, 1e-9)
        res["strace"][op] = {"syscalls": sum(count.values()),
                             "top": dict(sorted(count.items(), key=lambda x: -x[1])[:8]),
                             "project_files_opened": len(files), "project_bytes_read": read,
                             "strace_ms": round(total * 1000, 1),
                             "share_before_walk": round((first - start) / total, 3) if first else None,
                             "share_walk_and_stat": round((last - first) / total, 3) if first else None,
                             "share_after_walk": round((end - last) / total, 3) if first else None}
        log.unlink()
    return res


PARTS = {"cold": part_cold, "cli": part_cli, "mcp": part_mcp, "incr": part_incr, "profile": part_profile}


def cell_env(c):
    return c.get("env", []) + [x["env"] for x in c.get("runs", []) + c.get("rss_runs", [])]


def cmd_run(a):
    ctx = Ctx(a)
    failed = 0
    for repo in a.repos:
        syms = symbols(ctx, repo)
        for name in a.tools:
            tool = TOOLS[name](ctx, repo)
            ctx.lock.release_if_old()
            parts = [p for p in a.parts if p in tool.parts or (p == "profile" and name == "codaris")]
            for part in parts:
                cell = ctx.cell(repo, tool.key, part)
                if cell.exists() and not a.force:
                    old = json.loads(cell.read_text())
                    if not (a.redo_contaminated and ("error" in old or any(e["contaminated"] for e in cell_env(old)))):
                        continue
                why = tool.unavailable()
                if why:
                    print(f"{repo} {tool.key} {part}: unavailable: {why}", flush=True)
                    continue
                t0 = time.time()
                try:
                    data = PARTS[part](ctx, tool, syms)
                except Exception as e:  # recorded, never a silent zero
                    failed += 1
                    data = {"error": f"{type(e).__name__}: {e}"[:600]}
                    with contextlib.suppress(Exception):
                        kill_all()
                data.update(repo=repo, tool=tool.key, part=part, at=int(time.time()))
                ctx.save(repo, tool.key, part, data)
                note = data.get("error", "ok") if repo in DEV else ("error" if "error" in data else "ok")
                ctx.lock.release_if_old()
                print(f"{repo} {tool.key} {part}: {note} ({time.time() - t0:.0f}s)", flush=True)
            if not a.keep and parts:
                shutil.rmtree(tool.base, ignore_errors=True)
    return 1 if failed else 0


# ---------------------------------------------------------------- A/B of two codaris builds

def cmd_ab(a):
    ctx = Ctx(a)
    bins = {"A": Path(a.codaris_a).resolve(), "B": Path(a.codaris_b).resolve()}
    order = lambda i: ("A", "B") if i % 2 == 0 else ("B", "A")  # noqa: E731
    for repo in a.repos:
        syms = symbols(ctx, repo)
        warm, qs = syms[-1], syms[:-1]
        t = {s: Codaris(ctx, repo, bins[s], f"ab-{a.label}-{s}") for s in "AB"}
        rows, envs, cold = [], [], {"A": [], "B": []}
        for tool in t.values():
            shutil.rmtree(tool.base, ignore_errors=True)
            tool.checkout()
            tool.warm_pages()

        def block_cold():
            got = {"A": [], "B": []}
            for i in range(a.cold_reps):
                for s in order(i):
                    t[s].clean()
                    r = t[s].index()
                    if r["rc"] != 0:
                        raise RuntimeError(f"index failed ({s}): {r['err'][-300:]}")
                    got[s].append({**rounded(r), "disk_kb": round(t[s].disk_kb(), 1)})
            return got

        def ops(tool, sym):
            b = tool.bin
            return {"version": [b, "version"], "find-symbol": [b, "find-symbol", sym], "search": [b, "search", sym],
                    "context": [b, "context", f"where is `{sym}` defined and who calls it"]}

        def block_cli(rep):
            out = []
            for s in "AB":
                for c in ops(t[s], warm[0]).values():
                    run_cmd(c, t[s].src, t[s].env())
            for j, (sym, files) in enumerate(qs):
                for op in ops(t["A"], sym):
                    ans = {}
                    for s in order(rep + j):
                        r = run_cmd(ops(t[s], sym)[op], t[s].src, t[s].env())
                        ans[s] = r["out"].replace(str(t[s].src), "")
                        out.append({"side": s, "op": f"cli {op}", "sym": sym, "rep": rep, "ms": round(r["ms"], 3),
                                    "err": r["rc"] != 0, "hit": any(f in r["out"] for f in files)})
                    if op != "version":
                        out[-1]["same"] = ans["A"] == ans["B"]
            return out

        def block_mcp():
            m = {s: Mcp(t[s].mcp_cmd(), t[s].src, t[s].env()) for s in "AB"}
            for s in "AB":
                for name, args in t[s].mcp_ops(warm[0]).values():
                    m[s].call(name, args)
            out = []
            for rep in range(MCP_ROUNDS):
                for j, (sym, files) in enumerate(qs):
                    for op, (name, args) in t["A"].mcp_ops(sym).items():
                        ans = {}
                        for s in order(rep + j):
                            ms, text, err = m[s].call(name, args)
                            ans[s] = text
                            out.append({"side": s, "op": op.replace("codaris ", ""), "sym": sym, "rep": rep,
                                        "ms": round(ms, 3), "err": err, "hit": any(f in text for f in files)})
                        out[-1]["same"] = ans["A"] == ans["B"]
            target = edit_target(ctx, repo)
            time.sleep(0.5)
            for i in range(INCR_REPS):
                for s in order(i):
                    r = incr_mcp_once(t[s], m[s], target, probe_name(repo, "abm", i))
                    out.append({"side": s, "op": "incr mcp", "sym": str(i), "rep": 0, "ms": r["ms"],
                                "err": not r["found"], "hit": r["found"]})
                    time.sleep(0.2)
            mem = {s: mem_kb(m[s].p.pid, "VmRSS:") for s in "AB"}
            for s in "AB":
                m[s].close()
            for i in range(INCR_REPS):
                for s in order(i):
                    r = incr_cli_once(t[s], target, probe_name(repo, "abc", i))
                    out.append({"side": s, "op": "incr cli", "sym": str(i), "rep": 0, "ms": r["ms"],
                                "err": not r["found"], "hit": r["found"]})
            for s in "AB":
                restore(ctx, t[s], target)
            return out, mem

        cold, env = ctx.lock.measure(block_cold, f"{repo} ab cold")
        envs.append(env)
        for rep in range(CLI_REPS):
            got, env = ctx.lock.measure(lambda rep=rep: block_cli(rep), f"{repo} ab cli")
            rows += got
            envs.append(env)
        (got, mem), env = ctx.lock.measure(block_mcp, f"{repo} ab mcp")
        rows += got
        envs.append(env)
        ctx.save(repo, f"ab-{a.label}", "ab", {"repo": repo, "rows": rows, "cold": cold, "warm_rss_kb": mem, "env": envs})
        print(f"{repo} ab: ok, foreign max {max(e['foreign_cores'] for e in envs)}", flush=True)
        for tool in t.values():
            shutil.rmtree(tool.base, ignore_errors=True)
    rep = report_ab(ctx, a.label, a.repos)
    rep["binaries"] = {s: {"file": bins[s].name, "sha256": sha(bins[s])} for s in "AB"}
    write_out(a.out, rep)
    print_ab(rep)
    return 0


def report_ab(ctx, label, repos):
    res = {"kind": "codaris A/B", "label": label, "ratio": "B / A of per-question medians; below 1 means B is faster"}
    for split, names in (("dev", DEV), ("heldout", HELD)):
        cells = [json.loads(ctx.cell(r, f"ab-{label}", "ab").read_text()) for r in repos
                 if r in names and ctx.cell(r, f"ab-{label}", "ab").exists()]
        if not cells:
            continue
        by = {}
        for c in cells:
            for r in c["rows"]:
                by.setdefault(r["op"], {"A": {}, "B": {}})[r["side"]].setdefault((c["repo"], r["sym"]), []).append(r)
        ops = {}
        for op, d in by.items():
            keys = sorted(d["A"])
            pa = [statistics.median(r["ms"] for r in d["A"][k]) for k in keys]
            pb = [statistics.median(r["ms"] for r in d["B"][k]) for k in keys]
            allr = {s: [r for k in keys for r in d[s][k]] for s in "AB"}
            same = [r["same"] for s in "AB" for r in allr[s] if "same" in r]
            ops[op] = {"questions": len(keys), **{f"{s}_{q}": v for s in "AB" for q, v in pct([r["ms"] for r in allr[s]]).items()},
                       **ratio_ci(pa, pb), "A_errors": sum(r["err"] for r in allr["A"]),
                       "B_errors": sum(r["err"] for r in allr["B"]), "A_hits": sum(r["hit"] for r in allr["A"]),
                       "B_hits": sum(r["hit"] for r in allr["B"]), "answers": len(allr["A"]),
                       "identical_answers": sum(same) if same else None}
        cold = {c["repo"]: {f"{s}_{k}": round(statistics.median(r[f] for r in c["cold"][s]), 1)
                            for s in "AB" for k, f in (("ms", "ms"), ("disk_kb", "disk_kb"))} for c in cells}
        ca, cb = [v["A_ms"] for v in cold.values()], [v["B_ms"] for v in cold.values()]
        res[split] = {"ops": ops, "cold_index": cold, "cold_index_ratio": ratio_ci(ca, cb),
                      "warm_rss_mb": {c["repo"]: {s: round(c["warm_rss_kb"][s] / 1024, 1) for s in "AB"} for c in cells},
                      "max_foreign_cores": max(e["foreign_cores"] for c in cells for e in c["env"]),
                      "contaminated_blocks": sum(e["contaminated"] for c in cells for e in c["env"])}
    return res


def print_ab(rep):
    for split in ("dev", "heldout"):
        if split not in rep:
            continue
        s = rep[split]
        print(f"\n[{split}] op: A p50/p95 -> B p50/p95 ms, ratio B/A of medians [95% CI], same answers")
        for op, r in s["ops"].items():
            print(f"  {op:22s} {r['A_p50']:8.2f}/{r['A_p95']:8.2f} -> {r['B_p50']:8.2f}/{r['B_p95']:8.2f}  "
                  f"{r['ratio']:.3f} [{r['ci'][0]:.3f}, {r['ci'][1]:.3f}]  {r['identical_answers']}/{r['answers']}"
                  f"  hits {r['A_hits']}/{r['B_hits']} err {r['A_errors']}/{r['B_errors']}")
        c = s["cold_index_ratio"]
        print(f"  cold index ratio {c['ratio']:.3f} [{c['ci'][0]:.3f}, {c['ci'][1]:.3f}]  {json.dumps(s['cold_index'])}")
        print(f"  warm RSS MB {json.dumps(s['warm_rss_mb'])}  foreign max {s['max_foreign_cores']}")


# ---------------------------------------------------------------- statistics

def quantile(v, q):
    s = sorted(v)
    k = (len(s) - 1) * q
    lo = math.floor(k)
    hi = min(lo + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def pct(v):
    return {"p50": round(quantile(v, .5), 3), "p95": round(quantile(v, .95), 3), "p99": round(quantile(v, .99), 3)}


def ratio_ci(base, new, n=2000):
    """Geometric mean of the paired ratios new/base with a bootstrap over questions."""
    logs = [math.log(b / a) for a, b in zip(base, new)]
    rng = random.Random(SEED)
    boots = [statistics.fmean(rng.choices(logs, k=len(logs))) for _ in range(n)]
    return {"ratio": round(math.exp(statistics.fmean(logs)), 4),
            "ci": [round(math.exp(quantile(boots, .025)), 4), round(math.exp(quantile(boots, .975)), 4)]}


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def write_out(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=False) + "\n")


# ---------------------------------------------------------------- report

FAMILIES = {  # reference operation -> operations of rivals that answer the same question
    "cli": ["codaris find-symbol", "codaris search"],
    "mcp": ["codaris mcp find_symbol", "codaris mcp search", "codaris mcp rank", "codaris mcp context"],
}


def cmd_report(a):
    ctx = Ctx(a)
    mine = f"codaris-{a.label}"
    keys = [mine] + [t for t in TOOLS if t != "codaris"]
    res = {"kind": "linux speed", "label": a.label, "seed": SEED,
           "codaris_sha256": sha(ctx.codaris) if ctx.codaris else None,
           "machine": {"cores": os.cpu_count(), "kernel": os.uname().release},
           "definitions": {
               "cold": "new process, no tool state, file contents in the page cache",
               "ratio": "codaris / rival, geometric mean of per-question median ratios, 95% bootstrap CI; above 1 = codaris slower",
               "hit": "the answer names a file in which ctags finds the definition",
               "foreign_cores": "CPU use of processes that are not ours, averaged over the block"}}
    for split, names in (("dev", DEV), ("heldout", HELD)):
        repos = [r for r in names if r in a.repos]
        cells = {(r, k, p): json.loads(ctx.cell(r, k, p).read_text())
                 for r in repos for k in keys for p in PARTS if ctx.cell(r, k, p).exists()}
        if cells:
            res[split] = report_split(cells, repos, keys, mine, split == "dev")
    if not any((r, "semble", p) for r in a.repos for p in PARTS if ctx.cell(r, "semble", p).exists()):
        res["unavailable"] = {"semble": "its two models are not available here (host blocked); add later with `run --tools semble --hf-home DIR`"}
    write_out(a.out, res)
    print_report(res, mine)
    return 0


def report_split(cells, repos, keys, mine, detail):
    out = {"repos": repos, "errors": {f"{r} {k} {p}": (c["error"] if detail else "error")
                                      for (r, k, p), c in cells.items() if "error" in c}}
    good = {k: c for k, c in cells.items() if "error" not in c}
    envs = [e for c in good.values() for e in cell_env(c)]
    out["load"] = {"blocks": len(envs), "contaminated": sum(e["contaminated"] for e in envs),
                   "repeated": sum(e["attempt"] > 1 for e in envs),
                   "max_foreign_cores": max(e["foreign_cores"] for e in envs)}
    # cold index
    cold = {}
    for r in repos:
        for k in keys:
            c = good.get((r, k, "cold"))
            if not c:
                continue
            ok = [x for x in c["runs"] if x["ok"]]
            if len(ok) < COLD_REPS:
                cold.setdefault(r, {})[k] = {"failed": c["runs"][-1].get("error", "?")[-200:] if detail else True}
                continue
            m = statistics.median
            cold.setdefault(r, {})[k] = {
                "ms": round(m(x["ms"] for x in ok), 1), "min_ms": round(min(x["ms"] for x in ok), 1),
                "max_ms": round(max(x["ms"] for x in ok), 1), "cpu_ms": round(m(x["user_ms"] + x["sys_ms"] for x in ok)),
                "peak_rss_mb": round(m(max(x["peak_sum_kb"], x["peak_one_kb"]) for x in c["rss_runs"]) / 1024, 1),
                "disk_mb": round(m(x["disk_kb"] for x in ok) / 1024, 2)}
    out["cold_index"] = cold
    ratios = {}
    for k in keys[1:]:
        both = [r for r in cold if "ms" in cold[r].get(k, {}) and "ms" in cold[r].get(mine, {})]
        if both:
            ratios[k] = {"repos": len(both), **{f: ratio_ci([cold[r][k][f] for r in both], [cold[r][mine][f] for r in both])
                                                for f in ("ms", "peak_rss_mb", "disk_mb")}}
    out["cold_index_ratio_codaris_over"] = ratios
    # latency
    for part in ("cli", "mcp"):
        by, per_repo = {}, {}
        for (r, k, p), c in good.items():
            if p != part:
                continue
            for x in c["rows"]:
                by.setdefault(x["op"], {}).setdefault((r, x["sym"]), []).append(x)
                per_repo.setdefault(x["op"], {}).setdefault(r, []).append(x)
        table = {}
        for op, d in by.items():
            rows = [x for v in d.values() for x in v]
            table[op] = {"n": len(rows), **pct([x["ms"] for x in rows]),
                         "hit_rate": round(sum(x["hit"] for x in rows) / len(rows), 3), "errors": sum(x["err"] for x in rows),
                         "median_bytes": statistics.median(x["bytes"] for x in rows),
                         "p50_by_repo": {r: round(quantile([x["ms"] for x in v], .5), 2) for r, v in per_repo[op].items()}}
        med = {op: {q: statistics.median(x["ms"] for x in v) for q, v in d.items()} for op, d in by.items()}
        comp = {}
        for ref in FAMILIES[part]:
            for op in med:
                if op.startswith("codaris") or ref not in med:
                    continue
                common = sorted(set(med[ref]) & set(med[op]))
                comp.setdefault(ref, {})[op] = {"questions": len(common), **ratio_ci([med[op][q] for q in common],
                                                                                   [med[ref][q] for q in common])}
        out[part] = {"table": table, "ratio_codaris_over": comp}
    out["mcp"]["servers"] = {r: {k: {"init_ms": good[r, k, "mcp"]["init_ms"], "first_answer_ms": good[r, k, "mcp"]["first_answer_ms"],
                                     **{n: round(good[r, k, "mcp"]["memory"][n + "_kb"] / 1024, 1) for n in ("rss", "pss")},
                                     "processes": good[r, k, "mcp"]["memory"]["processes"]}
                                 for k in keys if (r, k, "mcp") in good} for r in repos}
    # incremental
    inc, med = {}, {}
    for (r, k, p), c in good.items():
        if p != "incr":
            continue
        for way in ("cli", "mcp"):
            if way in c:
                v = [x["ms"] for x in c[way] if x["found"]]
                op = f"{k.replace(mine, 'codaris')} {way}"
                inc.setdefault(op, {})[r] = {"median_ms": round(statistics.median(v), 1) if v else None,
                                             "max_ms": round(max(v), 1) if v else None, "found": f"{len(v)}/{len(c[way])}",
                                             "first_answer_right": sum(x["found"] and x["asked"] == 1 for x in c[way])}
                if v:
                    med.setdefault(op, {})[r] = statistics.median(v)
    out["incremental"] = {"by_repo": inc, "pooled_median_ms": {op: round(statistics.median(v.values()), 1) for op, v in med.items()},
                          "ratio_codaris_over": {ref: {op: ratio_ci([med[op][r] for r in sorted(set(med[op]) & set(med[ref]))],
                                                                    [med[ref][r] for r in sorted(set(med[op]) & set(med[ref]))])
                                                       for op in med if not op.startswith("codaris") and set(med[op]) & set(med[ref])}
                                                 for ref in ("codaris cli", "codaris mcp") if ref in med}}
    prof = {r: {k: v for k, v in good[r, mine, "profile"].items() if k in ("plain", "mean_cpu", "strace")}
            for r in repos if (r, mine, "profile") in good}
    out["codaris_cold_process"] = prof
    if detail:
        d = {}
        for (r, k, p), c in good.items():
            if p in ("cli", "mcp"):
                q = d.setdefault(r, {}).setdefault("truth", c["truth"])
                assert q == c["truth"]
                for x in c["rows"]:
                    e = d[r].setdefault(x["op"], {}).setdefault(x["sym"], {"ms": [], "hit": x["hit"]})
                    e["ms"].append(round(x["ms"], 2))
                    if not x["hit"] and "answer" in x:
                        e["answer"] = x.get("error") or x["answer"]
        out["per_question"] = d
    return out


def print_report(res, mine):
    for split in ("dev", "heldout"):
        s = res.get(split)
        if not s:
            continue
        print(f"\n===== {split}: {', '.join(s['repos'])}\nload {s['load']}\nerrors {s['errors']}")
        print("cold index: ms / peak RSS MB / disk MB")
        for r, t in s["cold_index"].items():
            print(f"  {r:9s}" + " | ".join(f"{k.replace(mine, 'codaris')} " + (f"{v['ms']:.0f}/{v['peak_rss_mb']:.0f}/{v['disk_mb']:.1f}"
                                                                                if "ms" in v else "FAILED") for k, v in t.items()))
        for k, v in s["cold_index_ratio_codaris_over"].items():
            print(f"  codaris/{k}: " + ", ".join(f"{f} {v[f]['ratio']:.3f} {v[f]['ci']}" for f in ("ms", "peak_rss_mb", "disk_mb")))
        for part in ("cli", "mcp"):
            print(f"{part}: p50 / p95 / p99 ms, hit rate, errors")
            for op, v in sorted(s[part]["table"].items(), key=lambda x: x[1]["p50"]):
                print(f"  {op:28s} {v['p50']:8.2f} {v['p95']:8.2f} {v['p99']:8.2f}  hit {v['hit_rate']:.2f} err {v['errors']}  {v['p50_by_repo']}")
            for ref, c in s[part]["ratio_codaris_over"].items():
                print(f"  {ref} over: " + "; ".join(f"{op} {v['ratio']:.2f} {v['ci']}" for op, v in c.items()))
        print("servers", json.dumps(s["mcp"]["servers"]))
        print("incremental median ms:", json.dumps(s["incremental"]["pooled_median_ms"]))
        for op, v in s["incremental"]["by_repo"].items():
            print(f"  {op:16s}", {r: (x["median_ms"], x["found"], x["first_answer_right"]) for r, x in v.items()})
        print("  ratios", json.dumps(s["incremental"]["ratio_codaris_over"]))
        for r, p in s["codaris_cold_process"].items():
            print(f"  profile {r}", {k: (v["ms"], p["mean_cpu"][k]["user_ms"], p["mean_cpu"][k]["sys_ms"]) for k, v in p["plain"].items()},
                  {k: (v["syscalls"], v["project_files_opened"], v["project_bytes_read"], v.get("share_before_walk"),
                       v.get("share_walk_and_stat"), v.get("share_after_walk")) for k, v in p["strace"].items()})


# ---------------------------------------------------------------- command line

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    csv = lambda s: s.split(",")  # noqa: E731

    def common(p):
        p.add_argument("--bench-root", default=os.environ.get("BENCH_ROOT"), required="BENCH_ROOT" not in os.environ)
        p.add_argument("--lock", help="lock file (default BENCH_ROOT/cpu.lock)")
        p.add_argument("--max-foreign", type=float, default=FOREIGN_LIMIT, help="CPU cores of other processes tolerated")
        p.add_argument("--state", help="work directory (default BENCH_ROOT/state/speed)")
        p.add_argument("--sealed", help="held-out per-question output (default BENCH_ROOT/sealed/speed)")
        p.add_argument("--repos", type=csv, default=DEV + HELD)

    p = sub.add_parser("run")
    common(p)
    p.add_argument("--codaris", required=True)
    p.add_argument("--label", required=True)
    p.add_argument("--tools", type=csv, default=list(TOOLS))
    p.add_argument("--parts", type=csv, default=list(PARTS))
    p.add_argument("--semble-model")
    p.add_argument("--semble-bin", type=Path, help="a semble installed with the extra [mcp]")
    p.add_argument("--semble-sparse-model")
    p.add_argument("--hf-home")
    p.add_argument("--force", action="store_true", help="measure again although a result exists")
    p.add_argument("--redo-contaminated", action="store_true", help="measure cells again that had foreign load or an error")
    p.add_argument("--keep", action="store_true", help="keep the working copies")
    p.set_defaults(fn=cmd_run)
    p = sub.add_parser("ab")
    common(p)
    p.add_argument("--codaris-a", required=True)
    p.add_argument("--codaris-b", required=True)
    p.add_argument("--label", required=True)
    p.add_argument("--cold-reps", type=int, default=5)
    p.add_argument("--out", required=True)
    p.set_defaults(fn=cmd_ab)
    p = sub.add_parser("report")
    common(p)
    p.add_argument("--codaris")
    p.add_argument("--label", required=True)
    p.add_argument("--out", required=True)
    p.set_defaults(fn=cmd_report)
    a = ap.parse_args()
    become_subreaper()
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
