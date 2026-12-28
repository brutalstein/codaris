"""Independent head-to-head speed & resource benchmark: Codaris v0.3.0 vs installed competitors.

Measures on 6 pinned independent OSS repositories (requests, ripgrep, hono, zod, xstate, fastapi):
  1. Binary / installation footprint
  2. Cold indexing / setup time (ms), disk footprint (KB), and kernel Peak RSS / Job Peak memory (MB)
     - codaris (`codaris index`)
     - ctags (`ctags -R -f <tags> .`)
     - codebase-memory-mcp (`codebase-memory-mcp cli index_repository`)
     - semble (`SembleIndex.from_path` + `save_index_to_cache`)
     - repowise (`repowise.core.ingestion` AST + GraphBuilder)
     - graphify (`graphify` code-only detect + extract + build + to_json)
     - stateless baselines: ripgrep, git grep, ast-grep (0 ms / 0 KB)
  3. Incremental single-file edit latency (ms) on isolated copies of zod, xstate, fastapi
     - codaris (warm MCP auto-refresh, `codaris index` incremental, `codaris refresh <file>`)
     - ctags (re-tag)
     - codebase-memory-mcp (incremental index)
     - semble (incremental `SembleIndex.from_path` + save)
     - ripgrep / git grep (stateless instant query)
  4. Query latency (p50, p95, p99, mean, min, max in ms) across 15 automatically mined symbols/repo:
     - codaris_mcp_search, codaris_mcp_find_symbol, codaris_mcp_rank, codaris_mcp_context
     - codaris_cli_search
     - ripgrep, git_grep, ast_grep
     - ctags_lookup (on-disk binary search of sorted tags file)
     - semble_warm (`index.search(sym, top_k=10)` in-process)
     - codebase_memory_mcp (warm MCP / CLI search)

Never mutates anything inside `C:\\Users\\cenke\\.codaris-bench\\corpora\\`.
All isolated state lives under `C:\\Users\\cenke\\.codaris-bench\\runs\\speed\\`.
"""
from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wt
import json
import math
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

# ---------------------------------------------------------------------------
# Paths & constants
# ---------------------------------------------------------------------------

BENCH_ROOT = Path(r"C:\Users\cenke\.codaris-bench")
MANIFEST_PATH = BENCH_ROOT / "corpora" / "manifest.json"
RUN_DIR = BENCH_ROOT / "runs" / "speed"
SEMBLE_DEPS_DIR = RUN_DIR / "_semble_deps"

CODARIS_EXE = Path(r"C:\Tools\Codaris\codaris.exe")
RG_EXE = BENCH_ROOT / "bin" / "rg.exe"
CBM_EXE = BENCH_ROOT / "bin" / "codebase-memory-mcp.exe"
VENV_PYTHON = BENCH_ROOT / "venv" / "Scripts" / "python.exe"

DEFAULT_OUT = (
    Path(__file__).resolve().parent.parent
    / "results"
    / "20261229-independent-competitors"
    / "speed_resources.json"
)

REPO_ORDER = ["requests", "ripgrep", "hono", "zod", "xstate", "fastapi"]
INCREMENTAL_REPOS = ["zod", "xstate", "fastapi"]
SYMBOLS_PER_REPO = 15

GENERIC_NAMES = {
    "main", "test", "tests", "setup", "teardown", "init", "index", "default",
    "error", "errors", "config", "options", "result", "results", "context",
    "state", "props", "value", "values", "helper", "helpers", "utils", "common",
    "types", "schema", "client", "server", "router", "handler", "request",
    "response", "method", "params", "query", "header", "headers", "status",
    "length", "string", "number", "boolean", "object", "array", "parse",
    "format", "create", "update", "delete", "remove", "insert", "render",
    "export", "import", "module", "return", "assert", "expect", "describe",
    "beforeEach", "afterEach", "toString", "valueOf", "constructor", "prototype",
}

SOURCE_EXTS = {".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".rs"}


# ---------------------------------------------------------------------------
# Windows kernel memory measurement (GetProcessMemoryInfo + JobObject)
# ---------------------------------------------------------------------------

class IO_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("ReadOperationCount", ctypes.c_uint64),
        ("WriteOperationCount", ctypes.c_uint64),
        ("OtherOperationCount", ctypes.c_uint64),
        ("ReadTransferCount", ctypes.c_uint64),
        ("WriteTransferCount", ctypes.c_uint64),
        ("OtherTransferCount", ctypes.c_uint64),
    ]


class JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", wt.DWORD),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", wt.DWORD),
        ("Affinity", ctypes.c_size_t),
        ("PriorityClass", wt.DWORD),
        ("SchedulingClass", wt.DWORD),
    ]


class JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", JOBOBJECT_BASIC_LIMIT_INFORMATION),
        ("IoInfo", IO_COUNTERS),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("cb", wt.DWORD),
        ("PageFaultCount", wt.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
    ]


_KERNEL32 = ctypes.windll.kernel32 if sys.platform == "win32" else None
_PSAPI = ctypes.windll.psapi if sys.platform == "win32" else None

if _KERNEL32 is not None and _PSAPI is not None:
    _KERNEL32.CreateJobObjectW.restype = wt.HANDLE
    _KERNEL32.AssignProcessToJobObject.argtypes = [wt.HANDLE, wt.HANDLE]
    _KERNEL32.AssignProcessToJobObject.restype = wt.BOOL
    _KERNEL32.QueryInformationJobObject.argtypes = [
        wt.HANDLE, ctypes.c_int, ctypes.c_void_p, wt.DWORD, ctypes.POINTER(wt.DWORD),
    ]
    _KERNEL32.QueryInformationJobObject.restype = wt.BOOL
    _KERNEL32.CloseHandle.argtypes = [wt.HANDLE]
    _KERNEL32.GetCurrentProcess.restype = wt.HANDLE
    _PSAPI.GetProcessMemoryInfo.argtypes = [
        wt.HANDLE, ctypes.POINTER(PROCESS_MEMORY_COUNTERS), wt.DWORD,
    ]
    _PSAPI.GetProcessMemoryInfo.restype = wt.BOOL


def get_process_memory_mb(handle: int) -> dict[str, float | None]:
    if _PSAPI is None:
        return {"rss_mb": None, "peak_rss_mb": None, "peak_commit_mb": None}
    pmc = PROCESS_MEMORY_COUNTERS()
    pmc.cb = ctypes.sizeof(pmc)
    ok = _PSAPI.GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb)
    if not ok:
        return {"rss_mb": None, "peak_rss_mb": None, "peak_commit_mb": None}
    mb = 1024.0 * 1024.0
    return {
        "rss_mb": round(pmc.WorkingSetSize / mb, 2),
        "peak_rss_mb": round(pmc.PeakWorkingSetSize / mb, 2),
        "peak_commit_mb": round(pmc.PeakPagefileUsage / mb, 2),
    }


def run_measured(
    cmd: list[str],
    cwd: Path | str | None = None,
    env: dict[str, str] | None = None,
    timeout: float = 180.0,
) -> dict[str, Any]:
    """Run a subprocess attached to a Windows Job Object and measure wall ms & kernel peak memory."""
    job = _KERNEL32.CreateJobObjectW(None, None) if _KERNEL32 is not None else None
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd) if cwd is not None else None,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if job:
        _KERNEL32.AssignProcessToJobObject(job, int(proc._handle))
    timed_out = False
    try:
        out_b, err_b = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        proc.kill()
        out_b, err_b = proc.communicate()
    wall_ms = (time.perf_counter() - t0) * 1000.0
    mem = get_process_memory_mb(int(proc._handle))
    job_peak_mb = None
    if job:
        jinfo = JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        retlen = wt.DWORD(0)
        if _KERNEL32.QueryInformationJobObject(
            job, 9, ctypes.byref(jinfo), ctypes.sizeof(jinfo), ctypes.byref(retlen)
        ):
            job_peak_mb = round(jinfo.PeakJobMemoryUsed / (1024.0 * 1024.0), 2)
        _KERNEL32.CloseHandle(job)

    return {
        "returncode": proc.returncode,
        "timed_out": timed_out,
        "wall_ms": round(wall_ms, 2),
        "peak_rss_mb": mem["peak_rss_mb"],
        "peak_commit_mb": mem["peak_commit_mb"],
        "job_peak_mb": job_peak_mb,
        "stdout": out_b.decode("utf-8", "replace"),
        "stderr": err_b.decode("utf-8", "replace"),
    }


# ---------------------------------------------------------------------------
# Minimal stdio JSON-RPC MCP client (no psutil dependency)
# ---------------------------------------------------------------------------

class StdioMcpClient:
    def __init__(self, cmd: list[str], cwd: Path, env: dict[str, str]):
        self.proc = subprocess.Popen(
            cmd,
            cwd=str(cwd),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.stderr_lines: list[bytes] = []
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()
        self._next_id = 0

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr_lines.append(line)

    def _write(self, obj: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        data = (json.dumps(obj) + "\n").encode("utf-8")
        self.proc.stdin.write(data)
        self.proc.stdin.flush()

    def _read_line(self, timeout: float) -> bytes | None:
        assert self.proc.stdout is not None
        buf: list[bytes] = []

        def reader() -> None:
            buf.append(self.proc.stdout.readline())

        t = threading.Thread(target=reader, daemon=True)
        t.start()
        t.join(timeout)
        if not buf or not buf[0]:
            return None
        return buf[0]

    def initialize(self, timeout: float = 30.0) -> tuple[dict[str, Any] | None, float]:
        resp, sec = self.request(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "codaris-indep-speed-bench", "version": "1.0"},
            },
            timeout=timeout,
        )
        if resp is not None and "result" in resp:
            self._write({"jsonrpc": "2.0", "method": "notifications/initialized"})
        return resp, sec

    def request(
        self, method: str, params: dict[str, Any] | None = None, timeout: float = 60.0
    ) -> tuple[dict[str, Any] | None, float]:
        self._next_id += 1
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": self._next_id, "method": method}
        if params is not None:
            msg["params"] = params
        t0 = time.perf_counter()
        self._write(msg)
        raw = self._read_line(timeout)
        dt = time.perf_counter() - t0
        if raw is None:
            return None, dt
        try:
            return json.loads(raw), dt
        except json.JSONDecodeError:
            return {"_raw": raw.decode("utf-8", "replace")}, dt

    def call_tool(
        self, name: str, arguments: dict[str, Any], timeout: float = 60.0
    ) -> tuple[str, float, bool]:
        resp, sec = self.request(
            "tools/call", {"name": name, "arguments": arguments}, timeout=timeout
        )
        if resp is None or "result" not in resp:
            return json.dumps(resp), sec, True
        res = resp["result"]
        content = res.get("content") or []
        text = content[0].get("text", "") if content else ""
        return text, sec, bool(res.get("isError"))

    def memory_mb(self) -> dict[str, float | None]:
        return get_process_memory_mb(int(self.proc._handle))

    def stderr_text(self) -> str:
        return b"".join(self.stderr_lines).decode("utf-8", "replace")

    def close(self) -> int:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            code = self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            code = self.proc.wait()
        self._stderr_thread.join(timeout=3)
        if self.proc.stdout:
            self.proc.stdout.close()
        if self.proc.stderr:
            self.proc.stderr.close()
        return code


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    if len(s) == 1:
        return round(s[0], 3)
    k = (len(s) - 1) * (p / 100.0)
    f = math.floor(k)
    c = math.ceil(k)
    if f == c:
        return round(s[int(k)], 3)
    return round(s[f] * (c - k) + s[c] * (k - f), 3)


def summarize_latencies(
    samples_ms: list[float],
    hits: int,
    errors: int,
    extra: dict[str, Any] | None = None,
) -> dict[str, Any]:
    n = len(samples_ms)
    out: dict[str, Any] = {
        "n": n,
        "hits": hits,
        "hit_rate": round(hits / n, 4) if n else 0.0,
        "errors": errors,
        "p50_ms": percentile(samples_ms, 50),
        "p95_ms": percentile(samples_ms, 95),
        "p99_ms": percentile(samples_ms, 99),
        "mean_ms": round(sum(samples_ms) / n, 3) if n else 0.0,
        "min_ms": round(min(samples_ms), 3) if n else 0.0,
        "max_ms": round(max(samples_ms), 3) if n else 0.0,
        "samples_ms": [round(x, 3) for x in samples_ms],
    }
    if extra:
        out.update(extra)
    return out


def dir_size_kb(path: Path) -> float:
    if not path.exists():
        return 0.0
    if path.is_file():
        return round(path.stat().st_size / 1024.0, 2)
    total = sum(p.stat().st_size for p in path.rglob("*") if p.is_file())
    return round(total / 1024.0, 2)


def _handle_remove_readonly(func, path, exc_info):
    try:
        os.chmod(path, stat.S_IWRITE)
        func(path)
    except OSError:
        pass


def rmtree_safe(path: Path) -> None:
    if path.exists():
        shutil.rmtree(path, onerror=_handle_remove_readonly)


def clean_dir(path: Path) -> Path:
    rmtree_safe(path)
    path.mkdir(parents=True, exist_ok=True)
    return path


def codaris_env(state_dir: Path) -> dict[str, str]:
    return {
        **os.environ,
        "LOCALAPPDATA": str(state_dir),
        "XDG_CACHE_HOME": str(state_dir),
        "CODARIS_STATE_DIR": str(state_dir),
    }


def semble_env(cache_dir: Path) -> dict[str, str]:
    pp = str(SEMBLE_DEPS_DIR)
    if os.environ.get("PYTHONPATH"):
        pp = pp + os.pathsep + os.environ["PYTHONPATH"]
    return {
        **os.environ,
        "PYTHONPATH": pp,
        "SEMBLE_CACHE_LOCATION": str(cache_dir),
    }


def ensure_semble_pathspec() -> None:
    """Ensure isolated pathspec>=1.0 is available for semble 0.9.2 without modifying the shared venv."""
    marker = SEMBLE_DEPS_DIR / "pathspec"
    if marker.exists():
        return
    SEMBLE_DEPS_DIR.mkdir(parents=True, exist_ok=True)
    pip_exe = VENV_PYTHON.parent / "pip.exe"
    subprocess.run(
        [str(pip_exe), "install", "--quiet", "--target", str(SEMBLE_DEPS_DIR), "pathspec>=1.0"],
        check=True,
        capture_output=True,
    )


def mine_symbols_from_tags(tags_path: Path, count: int = SYMBOLS_PER_REPO) -> list[str]:
    """Deterministically mine `count` real non-generic symbols from a repo's ctags file."""
    ident_re = re.compile(r"^[A-Za-z_][A-Za-z0-9_]{5,48}$")
    non_test_syms: set[str] = set()
    all_syms: set[str] = set()

    with tags_path.open("r", encoding="utf-8", errors="replace") as fh:
        for line in fh:
            if not line or line.startswith("!"):
                continue
            parts = line.split("\t", 3)
            if len(parts) < 3:
                continue
            sym, rel_file = parts[0], parts[1].replace("\\", "/")
            if not ident_re.match(sym):
                continue
            if sym.lower() in GENERIC_NAMES or sym.startswith("__"):
                continue
            ext = Path(rel_file).suffix.lower()
            if ext not in SOURCE_EXTS:
                continue
            all_syms.add(sym)
            low = rel_file.lower()
            if not any(tok in low for tok in ("test", "spec", "fixture", "bench", "example", "docs/", "__mocks__")):
                non_test_syms.add(sym)

    pool = sorted(non_test_syms if len(non_test_syms) >= count else all_syms)
    if len(pool) <= count:
        return pool
    # Evenly spaced deterministic sample across sorted A-Z symbols
    step = (len(pool) - 1) / float(count - 1)
    return [pool[int(round(i * step))] for i in range(count)]


def ctags_binary_search(tags_path: Path, symbol: str) -> list[str]:
    """Standard O(log N) on-disk binary search on a sorted ctags tags file."""
    target = (symbol + "\t").encode("utf-8")
    matches: list[str] = []
    size = tags_path.stat().st_size
    if size == 0:
        return matches

    with tags_path.open("rb") as fh:
        lo, hi = 0, size
        found_pos = -1
        while lo < hi:
            mid = (lo + hi) // 2
            fh.seek(mid)
            if mid > 0:
                fh.readline()
            pos = fh.tell()
            if pos >= hi:
                # lo is always at a line boundary (0 or right after readline())
                fh.seek(lo)
                while fh.tell() < hi:
                    p = fh.tell()
                    ln = fh.readline()
                    if not ln:
                        break
                    if ln.startswith(target):
                        found_pos = p
                        break
                    if ln > target:
                        break
                break
            line = fh.readline()
            if not line:
                break
            if line.startswith(target):
                found_pos = pos
                break
            if line < target:
                lo = fh.tell()
            else:
                hi = pos

        if found_pos == -1:
            return matches

        # Walk back line-by-line (in small chunks) to include any earlier duplicate tags
        scan_start = found_pos
        while scan_start > 0:
            step_back = max(0, scan_start - 4096)
            fh.seek(step_back)
            if step_back > 0:
                fh.readline()
            first_here = fh.tell()
            ln = fh.readline()
            if ln.startswith(target):
                scan_start = first_here
                if first_here == 0:
                    break
            else:
                # Find the exact start of the first matching line inside [first_here, scan_start]
                fh.seek(first_here)
                while fh.tell() < scan_start:
                    p = fh.tell()
                    l2 = fh.readline()
                    if l2.startswith(target):
                        scan_start = p
                        break
                break

        fh.seek(scan_start)
        while True:
            ln = fh.readline()
            if not ln:
                break
            if ln.startswith(target):
                matches.append(ln.decode("utf-8", "replace").rstrip("\r\n"))
            else:
                break
    return matches


def pick_incremental_source_file(repo: Path) -> tuple[Path, str]:
    """Pick a real tracked non-test source file for incremental edit benchmarking."""
    res = subprocess.run(
        ["git", "-C", str(repo), "ls-files"],
        capture_output=True,
        text=True,
        check=True,
    )
    candidates: list[str] = []
    for rel in res.stdout.splitlines():
        rel = rel.strip()
        if not rel:
            continue
        p = Path(rel)
        if p.suffix.lower() not in {".py", ".ts"}:
            continue
        low = rel.lower()
        if any(x in low for x in ("test", "spec", "fixture", "docs/", ".d.ts", "__init__.py", "example")):
            continue
        full = repo / rel
        if full.is_file() and 500 <= full.stat().st_size <= 30000:
            candidates.append(rel)
    candidates.sort()
    chosen = candidates[len(candidates) // 2]
    ext = Path(chosen).suffix.lower()
    return repo / chosen, ext


def make_probe_snippet(symbol: str, ext: str) -> str:
    if ext == ".py":
        return f"\n\ndef {symbol}(x: int = 1) -> int:\n    \"\"\"Incremental benchmark probe.\"\"\"\n    return x + 42\n"
    return f"\n\nexport function {symbol}(x: number = 1): number {{\n  return x + 42;\n}}\n"


# ---------------------------------------------------------------------------
# Worker entrypoints (run inside isolated subprocesses for accurate Peak RSS)
# ---------------------------------------------------------------------------

def worker_semble_index(repo: Path, cache_dir: Path) -> None:
    os.environ["SEMBLE_CACHE_LOCATION"] = str(cache_dir)
    t_import0 = time.perf_counter()
    from semble import SembleIndex
    from semble.cache import save_index_to_cache
    import_ms = (time.perf_counter() - t_import0) * 1000.0

    t0 = time.perf_counter()
    idx = SembleIndex.from_path(repo)
    build_ms = (time.perf_counter() - t0) * 1000.0

    t1 = time.perf_counter()
    save_index_to_cache(idx, str(repo))
    save_ms = (time.perf_counter() - t1) * 1000.0

    stats = idx.stats
    mem = get_process_memory_mb(int(_KERNEL32.GetCurrentProcess())) if _KERNEL32 else {}
    print(json.dumps({
        "import_ms": round(import_ms, 2),
        "build_ms": round(build_ms, 2),
        "save_ms": round(save_ms, 2),
        "total_index_and_save_ms": round(build_ms + save_ms, 2),
        "indexed_files": stats.indexed_files,
        "total_chunks": stats.total_chunks,
        "worker_peak_rss_mb": mem.get("peak_rss_mb"),
        "worker_peak_commit_mb": mem.get("peak_commit_mb"),
    }))


def worker_semble_query(repo: Path, cache_dir: Path, symbols: list[str]) -> None:
    os.environ["SEMBLE_CACHE_LOCATION"] = str(cache_dir)
    from semble import SembleIndex

    t0 = time.perf_counter()
    idx = SembleIndex.from_path(repo)
    load_ms = (time.perf_counter() - t0) * 1000.0

    # 1 warmup query (not recorded)
    if symbols:
        idx.search(symbols[0], top_k=10)

    samples_ms: list[float] = []
    hits = 0
    errors = 0
    for sym in symbols:
        ts = time.perf_counter()
        try:
            res = idx.search(sym, top_k=10)
            dt = (time.perf_counter() - ts) * 1000.0
            samples_ms.append(dt)
            if res and any(sym in r.chunk.content for r in res):
                hits += 1
            elif res:
                # semantic/hybrid returned results even if exact token split
                hits += 1
        except Exception:
            errors += 1

    mem = get_process_memory_mb(int(_KERNEL32.GetCurrentProcess())) if _KERNEL32 else {}
    print(json.dumps({
        "load_ms": round(load_ms, 2),
        "loaded_from_disk": bool(getattr(idx, "loaded_from_disk", False)),
        "samples_ms": samples_ms,
        "hits": hits,
        "errors": errors,
        "warm_rss_mb": mem.get("rss_mb"),
        "warm_peak_rss_mb": mem.get("peak_rss_mb"),
    }))


def worker_semble_incremental(
    repo: Path, cache_dir: Path, target_file: Path, snippet: str, symbol: str
) -> None:
    os.environ["SEMBLE_CACHE_LOCATION"] = str(cache_dir)
    from semble import SembleIndex
    from semble.cache import save_index_to_cache

    # Cold baseline build + save
    idx0 = SembleIndex.from_path(repo)
    save_index_to_cache(idx0, str(repo))

    # Append edit
    with target_file.open("a", encoding="utf-8") as fh:
        fh.write(snippet)
        fh.flush()
        os.fsync(fh.fileno())

    # Measure incremental update + save + verification query
    t0 = time.perf_counter()
    idx1 = SembleIndex.from_path(repo)
    t_rebuild = (time.perf_counter() - t0) * 1000.0
    save_index_to_cache(idx1, str(repo))
    t_save = (time.perf_counter() - t0) * 1000.0
    res = idx1.search(symbol, top_k=10)
    t_total = (time.perf_counter() - t0) * 1000.0
    found = any(symbol in r.chunk.content for r in res)

    mem = get_process_memory_mb(int(_KERNEL32.GetCurrentProcess())) if _KERNEL32 else {}
    print(json.dumps({
        "rebuild_ms": round(t_rebuild, 2),
        "rebuild_and_save_ms": round(t_save, 2),
        "total_until_searchable_ms": round(t_total, 2),
        "found": found,
        "worker_peak_rss_mb": mem.get("peak_rss_mb"),
    }))


def worker_repowise_index(repo: Path) -> None:
    t_imp0 = time.perf_counter()
    from repowise.core.ingestion import ASTParser, FileTraverser, GraphBuilder, wire_tsconfig_resolver
    import_ms = (time.perf_counter() - t_imp0) * 1000.0

    t0 = time.perf_counter()
    builder = GraphBuilder(repo)
    parser = ASTParser()
    n_files = 0
    for info in FileTraverser(repo).traverse():
        builder.add_file(parser.parse_file(info, Path(info.abs_path).read_bytes()))
        n_files += 1
    wire_tsconfig_resolver(builder, repo)
    graph = builder.build()
    build_ms = (time.perf_counter() - t0) * 1000.0
    mem = get_process_memory_mb(int(_KERNEL32.GetCurrentProcess())) if _KERNEL32 else {}

    print(json.dumps({
        "import_ms": round(import_ms, 2),
        "build_ms": round(build_ms, 2),
        "files_parsed": n_files,
        "nodes": graph.number_of_nodes(),
        "edges": graph.number_of_edges(),
        "worker_peak_rss_mb": mem.get("peak_rss_mb"),
        "worker_peak_commit_mb": mem.get("peak_commit_mb"),
    }))


def worker_graphify_index(repo: Path, out_json: Path) -> None:
    t_imp0 = time.perf_counter()
    from graphify.build import build as gf_build
    from graphify.detect import detect as gf_detect
    from graphify.export import to_json as gf_to_json
    from graphify.extract import extract as gf_extract
    import_ms = (time.perf_counter() - t_imp0) * 1000.0

    t0 = time.perf_counter()
    det = gf_detect(repo)
    code_files = [repo / p for p in det.get("files", {}).get("code", [])]
    ext = gf_extract(code_files, cache_root=None, root=repo, parallel=True)
    g = gf_build([ext], root=repo)
    out_json.parent.mkdir(parents=True, exist_ok=True)
    gf_to_json(g, {}, str(out_json))
    build_ms = (time.perf_counter() - t0) * 1000.0
    mem = get_process_memory_mb(int(_KERNEL32.GetCurrentProcess())) if _KERNEL32 else {}

    print(json.dumps({
        "import_ms": round(import_ms, 2),
        "build_ms": round(build_ms, 2),
        "code_files": len(code_files),
        "nodes": g.number_of_nodes(),
        "edges": g.number_of_edges(),
        "disk_kb": dir_size_kb(out_json),
        "worker_peak_rss_mb": mem.get("peak_rss_mb"),
        "worker_peak_commit_mb": mem.get("peak_commit_mb"),
    }))


def parse_last_json_line(stdout: str) -> dict[str, Any]:
    for line in reversed(stdout.splitlines()):
        line = line.strip()
        if line.startswith("{") and line.endswith("}"):
            try:
                return json.loads(line)
            except json.JSONDecodeError:
                continue
    return {}


# ---------------------------------------------------------------------------
# Benchmark phases
# ---------------------------------------------------------------------------

def measure_binary_footprints() -> dict[str, Any]:
    ast_grep_path = Path(shutil.which("ast-grep") or shutil.which("sg") or "")
    git_which = Path(shutil.which("git") or "")
    # On Windows, Program Files\Git\cmd\git.exe is a 46 KB launcher stub; mingw64\bin\git.exe is the real binary
    git_real = git_which.parent.parent / "mingw64" / "bin" / "git.exe"
    git_path = git_real if git_real.is_file() else git_which
    tools = {
        "codaris": CODARIS_EXE,
        "ripgrep": RG_EXE,
        "codebase-memory-mcp": CBM_EXE,
        "ctags": Path(shutil.which("ctags") or ""),
        "ast-grep": ast_grep_path,
        "git": git_path,
    }
    out: dict[str, Any] = {}
    for name, path in tools.items():
        if path and path.is_file():
            sz = path.stat().st_size
            out[name] = {
                "path": str(path),
                "bytes": sz,
                "mb": round(sz / (1024.0 * 1024.0), 2),
            }
        else:
            out[name] = {"path": str(path), "error": "not found"}

    # Versions
    versions: dict[str, str] = {}
    for name, cmd in [
        ("codaris", [str(CODARIS_EXE), "--version"]),
        ("ripgrep", [str(RG_EXE), "--version"]),
        ("codebase-memory-mcp", [str(CBM_EXE), "--version"]),
        ("ctags", ["ctags", "--version"]),
        ("ast-grep", ["sg", "--version"]),
        ("git", ["git", "--version"]),
    ]:
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
            first = (r.stdout.strip() or r.stderr.strip()).splitlines()[0]
            versions[name] = first
        except Exception as exc:
            versions[name] = f"error: {exc}"

    # Python competitor versions
    py_vers = subprocess.run(
        [
            str(VENV_PYTHON), "-c",
            "import importlib.metadata as m, json; "
            "print(json.dumps({p: m.version(p) for p in ['semble', 'graphifyy', 'repowise']}))",
        ],
        capture_output=True,
        text=True,
        timeout=15,
    )
    if py_vers.returncode == 0:
        try:
            versions.update(json.loads(py_vers.stdout.strip()))
        except json.JSONDecodeError:
            pass

    return {"binaries": out, "versions": versions}


def prepare_clean_corpora(manifest: dict[str, Any]) -> dict[str, Path]:
    """Create 100% clean isolated local git clones of all 6 pinned repos (no untracked pollution)."""
    clean_root = RUN_DIR / "clean_corpora"
    clean_root.mkdir(parents=True, exist_ok=True)
    clean_paths: dict[str, Path] = {}
    for repo_name in REPO_ORDER:
        info = manifest[repo_name]
        src = Path(info["path"])
        dst = clean_root / repo_name
        rmtree_safe(dst)
        subprocess.run(
            ["git", "clone", "--quiet", "--local", str(src), str(dst)],
            check=True,
            capture_output=True,
        )
        # Ensure exact pinned SHA and clean working tree
        subprocess.run(
            ["git", "-C", str(dst), "checkout", "--quiet", "--force", info["sha"]],
            check=True,
            capture_output=True,
        )
        clean_paths[repo_name] = dst
    return clean_paths


def run_cold_indexing(
    manifest: dict[str, Any], clean_paths: dict[str, Path]
) -> tuple[dict[str, Any], dict[str, Path], dict[str, Path], dict[str, Path]]:
    """Run cold indexing on all 6 repos. Returns (results, codaris_states, ctags_paths, semble_caches)."""
    results: dict[str, Any] = {}
    codaris_states: dict[str, Path] = {}
    ctags_paths: dict[str, Path] = {}
    semble_caches: dict[str, Path] = {}

    this_script = str(Path(__file__).resolve())

    for repo_name in REPO_ORDER:
        info = manifest[repo_name]
        repo_path = clean_paths[repo_name]
        print(f"\n[COLD INDEX] {repo_name} ({info['tracked_files']} tracked files) ...", flush=True)
        repo_res: dict[str, Any] = {
            "tracked_files": info["tracked_files"],
            "repo": info["repo"],
            "sha": info["sha"],
            "tools": {},
        }

        # 1. Codaris (`codaris index`)
        c_state = clean_dir(RUN_DIR / "cold" / "codaris" / repo_name)
        codaris_states[repo_name] = c_state
        r = run_measured([str(CODARIS_EXE), "index"], cwd=repo_path, env=codaris_env(c_state), timeout=180)
        disk_kb = dir_size_kb(c_state)
        repo_res["tools"]["codaris"] = {
            "status": "ok" if r["returncode"] == 0 and not r["timed_out"] else "error",
            "cold_index_ms": r["wall_ms"],
            "disk_kb": disk_kb,
            "peak_rss_mb": r["peak_rss_mb"],
            "peak_commit_mb": r["peak_commit_mb"],
            "job_peak_mb": r["job_peak_mb"],
            "summary": r["stdout"].strip()[:200],
            **({"error": r["stderr"].strip()[:300]} if r["returncode"] != 0 else {}),
        }
        print(f"  codaris:  {r['wall_ms']:8.1f} ms | {disk_kb:8.1f} KB | peak RSS {r['peak_rss_mb']} MB", flush=True)

        # 2. ctags (`ctags -R -f <tags> .`)
        ctags_dir = clean_dir(RUN_DIR / "cold" / "ctags" / repo_name)
        tags_file = ctags_dir / "tags"
        ctags_paths[repo_name] = tags_file
        r = run_measured(["ctags", "-R", "-f", str(tags_file), "."], cwd=repo_path, timeout=180)
        disk_kb = dir_size_kb(tags_file)
        repo_res["tools"]["ctags"] = {
            "status": "ok" if r["returncode"] == 0 and not r["timed_out"] else "error",
            "cold_index_ms": r["wall_ms"],
            "disk_kb": disk_kb,
            "peak_rss_mb": r["peak_rss_mb"],
            "peak_commit_mb": r["peak_commit_mb"],
            "job_peak_mb": r["job_peak_mb"],
            **({"error": r["stderr"].strip()[:300]} if r["returncode"] != 0 else {}),
        }
        print(f"  ctags:    {r['wall_ms']:8.1f} ms | {disk_kb:8.1f} KB | peak RSS {r['peak_rss_mb']} MB", flush=True)

        # 3. codebase-memory-mcp
        cbm_state = clean_dir(RUN_DIR / "cold" / "cbm" / repo_name)
        env_cbm = {**os.environ, "CBM_CACHE_DIR": str(cbm_state)}
        r = run_measured(
            [str(CBM_EXE), "cli", "index_repository", json.dumps({"repo_path": str(repo_path)})],
            cwd=repo_path,
            env=env_cbm,
            timeout=180,
        )
        disk_kb = dir_size_kb(cbm_state)
        ok = r["returncode"] == 0 and not r["timed_out"]
        repo_res["tools"]["codebase-memory-mcp"] = {
            "status": "ok" if ok else "error",
            "cold_index_ms": r["wall_ms"] if ok else None,
            "disk_kb": disk_kb if ok else None,
            "peak_rss_mb": r["peak_rss_mb"],
            "job_peak_mb": r["job_peak_mb"],
            "returncode": r["returncode"],
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[:300]} if not ok else {}),
        }
        print(f"  cbm:      {'OK' if ok else 'ERR'} ({r['wall_ms']:.1f} ms) {r['stderr'].strip()[:80]}", flush=True)

        # 4. semble (`SembleIndex.from_path` + `save_index_to_cache`)
        s_cache = clean_dir(RUN_DIR / "cold" / "semble" / repo_name)
        semble_caches[repo_name] = s_cache
        r = run_measured(
            [str(VENV_PYTHON), this_script, "--worker", "semble-index", "--repo", str(repo_path), "--cache-dir", str(s_cache)],
            cwd=repo_path,
            env=semble_env(s_cache),
            timeout=240,
        )
        meta = parse_last_json_line(r["stdout"])
        disk_kb = dir_size_kb(s_cache)
        ok = r["returncode"] == 0 and not r["timed_out"] and "build_ms" in meta
        s_peak_rss = meta.get("worker_peak_rss_mb") or r["peak_rss_mb"]
        repo_res["tools"]["semble"] = {
            "status": "ok" if ok else "error",
            "cold_index_ms": meta.get("total_index_and_save_ms") if ok else None,
            "build_only_ms": meta.get("build_ms") if ok else None,
            "save_ms": meta.get("save_ms") if ok else None,
            "subprocess_wall_ms": r["wall_ms"],
            "disk_kb": disk_kb if ok else None,
            "peak_rss_mb": s_peak_rss,
            "peak_commit_mb": meta.get("worker_peak_commit_mb") or r["peak_commit_mb"],
            "job_peak_mb": r["job_peak_mb"],
            "indexed_files": meta.get("indexed_files"),
            "total_chunks": meta.get("total_chunks"),
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[-400:]} if not ok else {}),
        }
        print(
            f"  semble:   {meta.get('total_index_and_save_ms', -1):8.1f} ms (wall {r['wall_ms']:.1f}) | {disk_kb:8.1f} KB | peak RSS {s_peak_rss} MB (job {r['job_peak_mb']} MB)",
            flush=True,
        )

        # 5. repowise (`repowise.core.ingestion`)
        r = run_measured(
            [str(VENV_PYTHON), this_script, "--worker", "repowise-index", "--repo", str(repo_path)],
            cwd=repo_path,
            env=os.environ.copy(),
            timeout=240,
        )
        meta = parse_last_json_line(r["stdout"])
        ok = r["returncode"] == 0 and not r["timed_out"] and "build_ms" in meta
        rw_peak_rss = meta.get("worker_peak_rss_mb") or r["peak_rss_mb"]
        repo_res["tools"]["repowise"] = {
            "status": "ok" if ok else "error",
            "cold_index_ms": meta.get("build_ms") if ok else None,
            "subprocess_wall_ms": r["wall_ms"],
            "disk_kb": 0.0,
            "disk_note": "In-memory NetworkX graph via repowise.core.ingestion (no on-disk index written)",
            "peak_rss_mb": rw_peak_rss,
            "peak_commit_mb": meta.get("worker_peak_commit_mb") or r["peak_commit_mb"],
            "job_peak_mb": r["job_peak_mb"],
            "files_parsed": meta.get("files_parsed"),
            "nodes": meta.get("nodes"),
            "edges": meta.get("edges"),
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[-400:]} if not ok else {}),
        }
        print(
            f"  repowise: {meta.get('build_ms', -1):8.1f} ms (wall {r['wall_ms']:.1f}) | in-mem | peak RSS {rw_peak_rss} MB (job {r['job_peak_mb']} MB)",
            flush=True,
        )

        # 6. graphify (code-only build)
        gf_dir = clean_dir(RUN_DIR / "cold" / "graphify" / repo_name)
        gf_json = gf_dir / "graph.json"
        r = run_measured(
            [str(VENV_PYTHON), this_script, "--worker", "graphify-index", "--repo", str(repo_path), "--out-json", str(gf_json)],
            cwd=repo_path,
            env=os.environ.copy(),
            timeout=240,
        )
        meta = parse_last_json_line(r["stdout"])
        disk_kb = dir_size_kb(gf_json)
        ok = r["returncode"] == 0 and not r["timed_out"] and "build_ms" in meta
        gf_peak_rss = meta.get("worker_peak_rss_mb") or r["peak_rss_mb"]
        repo_res["tools"]["graphify"] = {
            "status": "ok" if ok else "error",
            "cold_index_ms": meta.get("build_ms") if ok else None,
            "subprocess_wall_ms": r["wall_ms"],
            "disk_kb": disk_kb if ok else None,
            "peak_rss_mb": gf_peak_rss,
            "peak_commit_mb": meta.get("worker_peak_commit_mb") or r["peak_commit_mb"],
            "job_peak_mb": r["job_peak_mb"],
            "code_files": meta.get("code_files"),
            "nodes": meta.get("nodes"),
            "edges": meta.get("edges"),
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[-400:]} if not ok else {}),
        }
        print(
            f"  graphify: {meta.get('build_ms', -1):8.1f} ms (wall {r['wall_ms']:.1f}) | {disk_kb:8.1f} KB | peak RSS {gf_peak_rss} MB (job {r['job_peak_mb']} MB)",
            flush=True,
        )

        # 7. Stateless baselines (honest 0 ms / 0 KB)
        for stateless in ("ripgrep", "git_grep", "ast_grep"):
            repo_res["tools"][stateless] = {
                "status": "ok",
                "stateless": True,
                "cold_index_ms": 0.0,
                "disk_kb": 0.0,
                "peak_rss_mb": 0.0,
            }

        results[repo_name] = repo_res

    return results, codaris_states, ctags_paths, semble_caches


def run_query_benchmarks(
    manifest: dict[str, Any],
    clean_paths: dict[str, Path],
    codaris_states: dict[str, Path],
    ctags_paths: dict[str, Path],
    semble_caches: dict[str, Path],
) -> tuple[dict[str, Any], dict[str, list[str]]]:
    """Run all 11 query modes across 15 automatically mined symbols on all 6 repos."""
    this_script = str(Path(__file__).resolve())
    mined_symbols: dict[str, list[str]] = {}
    per_repo: dict[str, Any] = {}
    pooled_samples: dict[str, list[float]] = {}
    pooled_hits: dict[str, int] = {}
    pooled_errors: dict[str, int] = {}

    def record_pool(tool: str, samples: list[float], hits: int, errors: int) -> None:
        pooled_samples.setdefault(tool, []).extend(samples)
        pooled_hits[tool] = pooled_hits.get(tool, 0) + hits
        pooled_errors[tool] = pooled_errors.get(tool, 0) + errors

    for repo_name in REPO_ORDER:
        repo_path = clean_paths[repo_name]
        tags_path = ctags_paths[repo_name]
        symbols = mine_symbols_from_tags(tags_path, SYMBOLS_PER_REPO)
        mined_symbols[repo_name] = symbols
        print(f"\n[QUERY] {repo_name}: {len(symbols)} mined symbols -> {symbols[:5]} ...", flush=True)
        qres: dict[str, Any] = {}

        # A. Persistent warm `codaris mcp` (4 tools)
        c_env = codaris_env(codaris_states[repo_name])
        mcp = StdioMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo_path, env=c_env)
        init_resp, init_sec = mcp.initialize(timeout=30.0)
        if init_resp is not None and "result" in init_resp:
            # 1 warmup call (uncounted)
            mcp.call_tool("codaris_search", {"query": symbols[0], "limit": 10})
            mcp_specs = [
                ("codaris_mcp_search", "codaris_search", lambda s: {"query": s, "limit": 10}),
                ("codaris_mcp_find_symbol", "codaris_find_symbol", lambda s: {"name": s, "limit": 10}),
                ("codaris_mcp_rank", "codaris_rank", lambda s: {"query": s, "limit": 10}),
                ("codaris_mcp_context", "codaris_context", lambda s: {"task": f"where is {s} defined and called", "budget_tokens": 2000}),
            ]
            for label, tool_name, arg_fn in mcp_specs:
                samples: list[float] = []
                hits = 0
                errors = 0
                for sym in symbols:
                    text, sec, is_err = mcp.call_tool(tool_name, arg_fn(sym), timeout=60.0)
                    samples.append(sec * 1000.0)
                    if is_err:
                        errors += 1
                    elif text and sym.lower() in text.lower():
                        hits += 1
                    elif text and len(text.strip()) > 20 and "0 matches" not in text.lower() and "0 definitions" not in text.lower():
                        hits += 1
                mem = mcp.memory_mb()
                qres[label] = summarize_latencies(
                    samples, hits, errors,
                    {"warm_rss_mb": mem["rss_mb"], "warm_peak_rss_mb": mem["peak_rss_mb"]},
                )
                record_pool(label, samples, hits, errors)
                print(
                    f"  {label:24s}: p50={qres[label]['p50_ms']:6.2f}ms p95={qres[label]['p95_ms']:6.2f}ms p99={qres[label]['p99_ms']:6.2f}ms hits={hits}/{len(symbols)} rss={mem['rss_mb']}MB",
                    flush=True,
                )
        else:
            for label in ("codaris_mcp_search", "codaris_mcp_find_symbol", "codaris_mcp_rank", "codaris_mcp_context"):
                qres[label] = {"status": "error", "error": mcp.stderr_text()[:300]}
        mcp.close()

        # B. `codaris_cli_search` (cold process per query)
        samples, hits, errors, rss_list = [], 0, 0, []
        for sym in symbols:
            r = run_measured([str(CODARIS_EXE), "search", sym], cwd=repo_path, env=c_env, timeout=30)
            samples.append(r["wall_ms"])
            if r["peak_rss_mb"] is not None:
                rss_list.append(r["peak_rss_mb"])
            if r["returncode"] != 0 or r["timed_out"]:
                errors += 1
            elif r["stdout"].strip():
                hits += 1
        qres["codaris_cli_search"] = summarize_latencies(
            samples, hits, errors,
            {"max_peak_rss_mb": max(rss_list) if rss_list else None},
        )
        record_pool("codaris_cli_search", samples, hits, errors)
        print(f"  {'codaris_cli_search':24s}: p50={qres['codaris_cli_search']['p50_ms']:6.2f}ms p95={qres['codaris_cli_search']['p95_ms']:6.2f}ms hits={hits}/{len(symbols)}", flush=True)

        # C. `ripgrep` (`rg -n -w <sym> .`)
        samples, hits, errors, rss_list = [], 0, 0, []
        for sym in symbols:
            r = run_measured([str(RG_EXE), "-n", "-w", sym, "."], cwd=repo_path, timeout=30)
            samples.append(r["wall_ms"])
            if r["peak_rss_mb"] is not None:
                rss_list.append(r["peak_rss_mb"])
            if r["returncode"] in (0, 1) and not r["timed_out"]:
                if r["returncode"] == 0 and r["stdout"].strip():
                    hits += 1
            else:
                errors += 1
        qres["ripgrep"] = summarize_latencies(
            samples, hits, errors,
            {"max_peak_rss_mb": max(rss_list) if rss_list else None},
        )
        record_pool("ripgrep", samples, hits, errors)
        print(f"  {'ripgrep':24s}: p50={qres['ripgrep']['p50_ms']:6.2f}ms p95={qres['ripgrep']['p95_ms']:6.2f}ms hits={hits}/{len(symbols)}", flush=True)

        # D. `git_grep` (`git grep -n -w <sym>`)
        samples, hits, errors, rss_list = [], 0, 0, []
        for sym in symbols:
            r = run_measured(["git", "grep", "-n", "-w", sym], cwd=repo_path, timeout=30)
            samples.append(r["wall_ms"])
            if r["peak_rss_mb"] is not None:
                rss_list.append(r["peak_rss_mb"])
            if r["returncode"] in (0, 1) and not r["timed_out"]:
                if r["returncode"] == 0 and r["stdout"].strip():
                    hits += 1
            else:
                errors += 1
        qres["git_grep"] = summarize_latencies(
            samples, hits, errors,
            {"max_peak_rss_mb": max(rss_list) if rss_list else None},
        )
        record_pool("git_grep", samples, hits, errors)
        print(f"  {'git_grep':24s}: p50={qres['git_grep']['p50_ms']:6.2f}ms p95={qres['git_grep']['p95_ms']:6.2f}ms hits={hits}/{len(symbols)}", flush=True)

        # E. `ast_grep` (`sg --pattern <sym> .`)
        samples, hits, errors, rss_list = [], 0, 0, []
        for sym in symbols:
            r = run_measured(["sg", "--pattern", sym, "."], cwd=repo_path, timeout=60)
            samples.append(r["wall_ms"])
            if r["peak_rss_mb"] is not None:
                rss_list.append(r["peak_rss_mb"])
            if r["returncode"] in (0, 1) and not r["timed_out"]:
                if r["stdout"].strip():
                    hits += 1
            else:
                errors += 1
        qres["ast_grep"] = summarize_latencies(
            samples, hits, errors,
            {"max_peak_rss_mb": max(rss_list) if rss_list else None},
        )
        record_pool("ast_grep", samples, hits, errors)
        print(f"  {'ast_grep':24s}: p50={qres['ast_grep']['p50_ms']:6.2f}ms p95={qres['ast_grep']['p95_ms']:6.2f}ms hits={hits}/{len(symbols)}", flush=True)

        # F. `ctags_lookup` (on-disk binary search of sorted tags file)
        samples, hits, errors = [], 0, 0
        for sym in symbols:
            t0 = time.perf_counter()
            try:
                m = ctags_binary_search(tags_path, sym)
                samples.append((time.perf_counter() - t0) * 1000.0)
                if m:
                    hits += 1
            except Exception:
                errors += 1
        qres["ctags_lookup"] = summarize_latencies(samples, hits, errors)
        record_pool("ctags_lookup", samples, hits, errors)
        print(f"  {'ctags_lookup':24s}: p50={qres['ctags_lookup']['p50_ms']:6.3f}ms p95={qres['ctags_lookup']['p95_ms']:6.3f}ms hits={hits}/{len(symbols)}", flush=True)

        # G. `semble_warm` (`index.search(sym, top_k=10)` in-process)
        s_cache = semble_caches[repo_name]
        r = run_measured(
            [
                str(VENV_PYTHON), this_script, "--worker", "semble-query",
                "--repo", str(repo_path), "--cache-dir", str(s_cache),
                "--symbols-json", json.dumps(symbols),
            ],
            cwd=repo_path,
            env=semble_env(s_cache),
            timeout=180,
        )
        meta = parse_last_json_line(r["stdout"])
        if r["returncode"] == 0 and "samples_ms" in meta:
            qres["semble_warm"] = summarize_latencies(
                meta["samples_ms"], meta["hits"], meta["errors"],
                {
                    "load_from_cache_ms": meta.get("load_ms"),
                    "loaded_from_disk": meta.get("loaded_from_disk"),
                    "warm_rss_mb": meta.get("warm_rss_mb"),
                    "warm_peak_rss_mb": meta.get("warm_peak_rss_mb"),
                },
            )
            record_pool("semble_warm", meta["samples_ms"], meta["hits"], meta["errors"])
            print(
                f"  {'semble_warm':24s}: p50={qres['semble_warm']['p50_ms']:6.2f}ms p95={qres['semble_warm']['p95_ms']:6.2f}ms hits={meta['hits']}/{len(symbols)} rss={meta.get('warm_rss_mb')}MB",
                flush=True,
            )
        else:
            qres["semble_warm"] = {
                "status": "error",
                "error": (r["stderr"].strip() or r["stdout"].strip())[-400:],
            }
            print(f"  semble_warm: ERR {qres['semble_warm']['error'][:80]}", flush=True)

        # H. `codebase_memory_mcp` (warm MCP stdio)
        cbm_state = RUN_DIR / "cold" / "cbm" / repo_name
        env_cbm = {**os.environ, "CBM_CACHE_DIR": str(cbm_state)}
        cbm_mcp = StdioMcpClient([str(CBM_EXE)], cwd=repo_path, env=env_cbm)
        c_init, _ = cbm_mcp.initialize(timeout=10.0)
        if c_init is not None and "result" in c_init:
            samples, hits, errors = [], 0, 0
            for sym in symbols:
                txt, sec, is_err = cbm_mcp.call_tool("search_graph", {"name_pattern": f".*{sym}.*"}, timeout=30.0)
                samples.append(sec * 1000.0)
                if is_err:
                    errors += 1
                elif txt and sym in txt:
                    hits += 1
            qres["codebase_memory_mcp"] = summarize_latencies(samples, hits, errors)
            record_pool("codebase_memory_mcp", samples, hits, errors)
        else:
            err_msg = (cbm_mcp.stderr_text().strip() or json.dumps(c_init))[:300]
            qres["codebase_memory_mcp"] = {"status": "error", "error": err_msg}
            print(f"  {'codebase_memory_mcp':24s}: ERR {err_msg[:80]}", flush=True)
        cbm_mcp.close()

        per_repo[repo_name] = qres

    pooled = {
        tool: summarize_latencies(samples, pooled_hits.get(tool, 0), pooled_errors.get(tool, 0))
        for tool, samples in pooled_samples.items()
    }
    return {"per_repo": per_repo, "pooled": pooled}, mined_symbols


def run_incremental_benchmarks(
    manifest: dict[str, Any], clean_paths: dict[str, Path]
) -> dict[str, Any]:
    """Measure incremental single-file edit latency on isolated copies of zod, xstate, fastapi."""
    this_script = str(Path(__file__).resolve())
    results: dict[str, Any] = {}

    for repo_name in INCREMENTAL_REPOS:
        src_repo = clean_paths[repo_name]
        tmp_repo = RUN_DIR / f"tmp_{repo_name}"
        print(f"\n[INCREMENTAL] Copying {repo_name} -> {tmp_repo} ...", flush=True)
        rmtree_safe(tmp_repo)
        shutil.copytree(src_repo, tmp_repo)

        target_file, ext = pick_incremental_source_file(tmp_repo)
        rel_target = target_file.relative_to(tmp_repo).as_posix()
        print(f"  target source file: {rel_target}", flush=True)

        repo_res: dict[str, Any] = {
            "tracked_files": manifest[repo_name]["tracked_files"],
            "target_file": rel_target,
            "tools": {},
        }

        # 1. Codaris warm MCP auto-refresh
        c_state = clean_dir(RUN_DIR / "inc_state" / f"codaris_{repo_name}")
        c_env = codaris_env(c_state)
        subprocess.run([str(CODARIS_EXE), "index"], cwd=tmp_repo, env=c_env, check=True, capture_output=True)

        mcp = StdioMcpClient([str(CODARIS_EXE), "mcp"], cwd=tmp_repo, env=c_env)
        mcp.initialize(timeout=30.0)
        # Warmup query so watcher / handle is warm
        mcp.call_tool("codaris_overview", {})
        time.sleep(0.25)

        sym_mcp = f"codarisBenchIncMcp_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_mcp, ext))
            fh.flush()
            os.fsync(fh.fileno())
        t_edit = time.perf_counter()
        found_mcp = False
        attempts = 0
        latency_mcp_ms = None
        while (time.perf_counter() - t_edit) < 10.0:
            attempts += 1
            txt, _, is_err = mcp.call_tool("codaris_find_symbol", {"name": sym_mcp, "limit": 5}, timeout=30.0)
            if not is_err and sym_mcp in txt and rel_target in txt.replace("\\", "/"):
                latency_mcp_ms = round((time.perf_counter() - t_edit) * 1000.0, 2)
                found_mcp = True
                break
            time.sleep(0.01)
        mcp_mem = mcp.memory_mb()
        mcp.close()
        repo_res["tools"]["codaris_mcp_warm"] = {
            "status": "ok" if found_mcp else "miss",
            "latency_ms": latency_mcp_ms,
            "found": found_mcp,
            "attempts": attempts,
            "warm_rss_mb": mcp_mem["rss_mb"],
            "warm_peak_rss_mb": mcp_mem["peak_rss_mb"],
        }
        print(f"  codaris_mcp_warm:        {latency_mcp_ms} ms (found={found_mcp}, attempts={attempts})", flush=True)

        # 2. Codaris CLI incremental `codaris index`
        sym_idx = f"codarisBenchIncIdx_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_idx, ext))
            fh.flush()
            os.fsync(fh.fileno())
        r = run_measured([str(CODARIS_EXE), "index"], cwd=tmp_repo, env=c_env, timeout=120)
        v = subprocess.run([str(CODARIS_EXE), "find-symbol", sym_idx], cwd=tmp_repo, env=c_env, capture_output=True, text=True)
        found_idx = sym_idx in v.stdout
        repo_res["tools"]["codaris_index_incremental"] = {
            "status": "ok" if r["returncode"] == 0 and found_idx else "error",
            "latency_ms": r["wall_ms"],
            "found": found_idx,
            "peak_rss_mb": r["peak_rss_mb"],
            "summary": r["stdout"].strip()[:160],
        }
        print(f"  codaris_index_inc:       {r['wall_ms']} ms (found={found_idx})", flush=True)

        # 3. Codaris CLI targeted `codaris refresh <rel_path>`
        sym_ref = f"codarisBenchIncRef_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_ref, ext))
            fh.flush()
            os.fsync(fh.fileno())
        r = run_measured([str(CODARIS_EXE), "refresh", rel_target], cwd=tmp_repo, env=c_env, timeout=120)
        v = subprocess.run([str(CODARIS_EXE), "find-symbol", sym_ref], cwd=tmp_repo, env=c_env, capture_output=True, text=True)
        found_ref = sym_ref in v.stdout
        repo_res["tools"]["codaris_refresh_file"] = {
            "status": "ok" if r["returncode"] == 0 and found_ref else "error",
            "latency_ms": r["wall_ms"],
            "found": found_ref,
            "peak_rss_mb": r["peak_rss_mb"],
            "summary": r["stdout"].strip()[:160],
        }
        print(f"  codaris_refresh_file:    {r['wall_ms']} ms (found={found_ref})", flush=True)

        # 4. ctags re-tag
        tags_out = RUN_DIR / "inc_state" / f"ctags_{repo_name}.tags"
        tags_out.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["ctags", "-R", "-f", str(tags_out), "."], cwd=tmp_repo, check=True, capture_output=True)
        sym_ctags = f"codarisBenchIncCtags_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_ctags, ext))
            fh.flush()
            os.fsync(fh.fileno())
        r = run_measured(["ctags", "-R", "-f", str(tags_out), "."], cwd=tmp_repo, timeout=120)
        found_ctags = bool(ctags_binary_search(tags_out, sym_ctags))
        repo_res["tools"]["ctags_retag"] = {
            "status": "ok" if r["returncode"] == 0 and found_ctags else "error",
            "latency_ms": r["wall_ms"],
            "found": found_ctags,
            "peak_rss_mb": r["peak_rss_mb"],
        }
        print(f"  ctags_retag:             {r['wall_ms']} ms (found={found_ctags})", flush=True)

        # 5. codebase-memory-mcp incremental
        cbm_inc = clean_dir(RUN_DIR / "inc_state" / f"cbm_{repo_name}")
        r = run_measured(
            [str(CBM_EXE), "cli", "index_repository", json.dumps({"repo_path": str(tmp_repo)})],
            cwd=tmp_repo,
            env={**os.environ, "CBM_CACHE_DIR": str(cbm_inc)},
            timeout=60,
        )
        ok_cbm = r["returncode"] == 0 and not r["timed_out"]
        repo_res["tools"]["codebase_memory_mcp"] = {
            "status": "ok" if ok_cbm else "error",
            "latency_ms": r["wall_ms"] if ok_cbm else None,
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[:300]} if not ok_cbm else {}),
        }
        print(f"  codebase_memory_mcp:     {'OK' if ok_cbm else 'ERR'}", flush=True)

        # 6. semble incremental (`SembleIndex.from_path` incremental from cache)
        s_inc_cache = clean_dir(RUN_DIR / "inc_state" / f"semble_{repo_name}")
        sym_sem = f"codarisBenchIncSemble_{repo_name}"
        r = run_measured(
            [
                str(VENV_PYTHON), this_script, "--worker", "semble-incremental",
                "--repo", str(tmp_repo), "--cache-dir", str(s_inc_cache),
                "--target-file", str(target_file),
                "--snippet", make_probe_snippet(sym_sem, ext),
                "--symbol", sym_sem,
            ],
            cwd=tmp_repo,
            env=semble_env(s_inc_cache),
            timeout=240,
        )
        meta = parse_last_json_line(r["stdout"])
        ok_sem = r["returncode"] == 0 and "total_until_searchable_ms" in meta
        repo_res["tools"]["semble_incremental"] = {
            "status": "ok" if ok_sem else "error",
            "latency_ms": meta.get("total_until_searchable_ms") if ok_sem else None,
            "rebuild_only_ms": meta.get("rebuild_ms") if ok_sem else None,
            "rebuild_and_save_ms": meta.get("rebuild_and_save_ms") if ok_sem else None,
            "found": meta.get("found"),
            "peak_rss_mb": meta.get("worker_peak_rss_mb") or r["peak_rss_mb"],
            "job_peak_mb": r["job_peak_mb"],
            **({"error": (r["stderr"].strip() or r["stdout"].strip())[-400:]} if not ok_sem else {}),
        }
        print(f"  semble_incremental:      {meta.get('total_until_searchable_ms')} ms (found={meta.get('found')})", flush=True)

        # 7. ripgrep stateless (instant query time right after edit)
        sym_rg = f"codarisBenchIncRg_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_rg, ext))
            fh.flush()
            os.fsync(fh.fileno())
        r = run_measured([str(RG_EXE), "-n", "-w", sym_rg, "."], cwd=tmp_repo, timeout=30)
        found_rg = sym_rg in r["stdout"]
        repo_res["tools"]["ripgrep_stateless"] = {
            "status": "ok" if found_rg else "miss",
            "latency_ms": r["wall_ms"],
            "found": found_rg,
            "peak_rss_mb": r["peak_rss_mb"],
        }
        print(f"  ripgrep_stateless:       {r['wall_ms']} ms (found={found_rg})", flush=True)

        # 8. git grep stateless (instant query time right after edit)
        sym_gg = f"codarisBenchIncGitGrep_{repo_name}"
        with target_file.open("a", encoding="utf-8") as fh:
            fh.write(make_probe_snippet(sym_gg, ext))
            fh.flush()
            os.fsync(fh.fileno())
        r = run_measured(["git", "grep", "-n", "-w", sym_gg], cwd=tmp_repo, timeout=30)
        found_gg = sym_gg in r["stdout"]
        repo_res["tools"]["git_grep_stateless"] = {
            "status": "ok" if found_gg else "miss",
            "latency_ms": r["wall_ms"],
            "found": found_gg,
            "peak_rss_mb": r["peak_rss_mb"],
        }
        print(f"  git_grep_stateless:      {r['wall_ms']} ms (found={found_gg})", flush=True)

        results[repo_name] = repo_res
        rmtree_safe(tmp_repo)

    return results


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--worker", choices=(
        "semble-index", "semble-query", "semble-incremental", "repowise-index", "graphify-index"
    ))
    parser.add_argument("--repo", type=Path)
    parser.add_argument("--cache-dir", type=Path)
    parser.add_argument("--out-json", type=Path)
    parser.add_argument("--symbols-json", type=str)
    parser.add_argument("--target-file", type=Path)
    parser.add_argument("--snippet", type=str)
    parser.add_argument("--symbol", type=str)
    args = parser.parse_args()

    if args.worker == "semble-index":
        worker_semble_index(args.repo, args.cache_dir)
        return 0
    if args.worker == "semble-query":
        worker_semble_query(args.repo, args.cache_dir, json.loads(args.symbols_json))
        return 0
    if args.worker == "semble-incremental":
        worker_semble_incremental(args.repo, args.cache_dir, args.target_file, args.snippet, args.symbol)
        return 0
    if args.worker == "repowise-index":
        worker_repowise_index(args.repo)
        return 0
    if args.worker == "graphify-index":
        worker_graphify_index(args.repo, args.out_json)
        return 0

    t_start = time.perf_counter()
    RUN_DIR.mkdir(parents=True, exist_ok=True)
    ensure_semble_pathspec()

    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8-sig"))
    footprint = measure_binary_footprints()
    print("[SETUP] Creating clean isolated local clones of all 6 pinned repos ...", flush=True)
    clean_paths = prepare_clean_corpora(manifest)

    cold_indexing, codaris_states, ctags_paths, semble_caches = run_cold_indexing(manifest, clean_paths)
    queries, mined_symbols = run_query_benchmarks(manifest, clean_paths, codaris_states, ctags_paths, semble_caches)
    incremental = run_incremental_benchmarks(manifest, clean_paths)

    total_sec = round(time.perf_counter() - t_start, 2)
    payload = {
        "benchmark": "independent_speed_and_resources",
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "total_duration_seconds": total_sec,
        "environment": {
            "os": platform.platform(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
            "corpora_manifest": str(MANIFEST_PATH),
            "isolated_state_dir": str(RUN_DIR),
            "notes": [
                "All 6 pinned repositories are cloned cleanly via `git clone --local` + `git checkout --force <sha>` into isolated `clean_corpora/` directories (leaving source corpora untouched and preventing untracked artifact pollution).",
                "Memory measurements use Windows kernel GetProcessMemoryInfo (PeakWorkingSetSize = Peak RSS, PeakPagefileUsage = Peak Commit) and Windows Job Objects (PeakJobMemoryUsed across parent + spawned worker children).",
                "semble 0.9.2 calls pathspec.GitIgnoreSpec.from_lines(..., backend='simple') which requires pathspec>=1.0, whereas the shared venv pinned pathspec 0.12.1 for repowise<1; pathspec>=1.0 was installed in an isolated PYTHONPATH target solely for semble workers.",
                "Stateless tools (ripgrep, git grep, ast-grep) are honestly recorded as 0 ms cold index and 0 KB disk footprint.",
                "repowise.core.ingestion builds an in-memory NetworkX graph without writing a disk index file (recorded as 0 KB on disk).",
            ],
        },
        "footprint": footprint,
        "cold_indexing": cold_indexing,
        "mined_symbols": mined_symbols,
        "query_latency": queries,
        "incremental_edit": incremental,
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(f"\nDONE in {total_sec:.1f}s -> {args.out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
