"""Independent head-to-head retrieval & bug-fix file localization benchmark.

Evaluates Codaris v0.3.0 (lexical-only, no dense model shipped) against real
installed competitors using ZERO author-written queries:
  - codaris_rank               (Codaris v0.3.0 `codaris_rank` via warm MCP)
  - codaris_context            (Codaris v0.3.0 `codaris_context` via warm MCP)
  - semble                     (Semble 0.9.2 hybrid model2vec dense + sparse)
  - codebase_memory_mcp        (codebase-memory-mcp v0.13.0 `search_graph` BM25)
  - codebase_memory_mcp_sem    (codebase-memory-mcp v0.13.0 `search_graph` semantic_query)
  - ripgrep_bm25               (ripgrep 16.0.0 IDF/BM25 multi-term file ranking)
  - ctags_symbol_rank          (Universal Ctags 6.2.1 symbol + path BM25 ranking)

Ground truth is mined deterministically from real git history across 6 pinned
independent OSS repositories (`requests`, `ripgrep`, `hono`, `zod`, `xstate`,
`fastapi`). Never modifies anything inside the corpora directory; all tool
state is isolated inside `--state-dir`.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import datetime as dt
import json
import math
import os
from pathlib import Path
import random
import re
import shutil
import statistics
import subprocess
import sys
import threading
import time
from typing import Any

# Default paths for the independent benchmark environment
DEFAULT_MANIFEST = Path(r"C:\Users\cenke\.codaris-bench\corpora\manifest.json")
DEFAULT_STATE_DIR = Path(r"C:\Users\cenke\.codaris-bench\runs\retrieval")
DEFAULT_CODARIS_EXE = Path(r"C:\Tools\Codaris\codaris.exe")
DEFAULT_RG_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\rg.exe")
DEFAULT_CBM_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\codebase-memory-mcp.exe")
DEFAULT_SEMBLE_PYTHON = Path(r"C:\Users\cenke\.codaris-bench\venv\Scripts\python.exe")
DEFAULT_OUT_PATH = (
    Path(__file__).resolve().parents[2]
    / "validation"
    / "results"
    / "20261229-independent-competitors"
    / "retrieval_localization.json"
)

CODE_EXTS = {".py", ".ts", ".tsx", ".js", ".jsx", ".rs"}

TEST_OR_NONSRC_DIR_SEGMENTS = {
    "test",
    "tests",
    "__tests__",
    "spec",
    "specs",
    "bench",
    "benches",
    "benchmark",
    "benchmarks",
    "example",
    "examples",
    "docs",
    "docs_src",
    "doc",
    "scripts",
    "fixture",
    "fixtures",
    "e2e",
    "__fixtures__",
    "__mocks__",
    "snapshots",
    "__snapshots__",
}

SKIP_SUBJECT_RE = re.compile(
    r"^(?:"
    r"merge\b|revert\b|bump\b|version\b|release\b|"
    r"chore\s*(?:\(release\)|\(deps\)|\(deps-dev\)|:?\s*(?:release|bump|version|format|fmt|lint|ci|docs|sync))|"
    r"docs(?:\([^)]*\))?:|ci(?:\([^)]*\))?:|test(?:\([^)]*\))?:|tests(?:\([^)]*\))?:|"
    r"style(?:\([^)]*\))?:|build(?:\([^)]*\))?:|fmt\b|format\b|v?\d+\.\d+\.\d+"
    r")",
    re.IGNORECASE,
)

BUG_FIX_RE = re.compile(
    r"\b(?:fix|fixes|fixed|bug|error|crash|handle|handles|prevent|avoid|support|"
    r"regression|issue|panic|fail|fails|failure|incorrect|wrong|broken|missing|"
    r"escape|parse|parsing|redirect|validate|validation|timeout|leak|race|"
    r"infinite|loop|null|undefined|empty|edge|invalid|properly|correctly|preserve)\b",
    re.IGNORECASE,
)

LEADING_EMOJI_RE = re.compile(
    r"^[\U00010000-\U0010ffff\u2600-\u27bf\ufe0f\u200d\s]+"
)
CONV_PREFIX_RE = re.compile(
    r"^(?:fix|feat|feature|refactor|perf|chore|bug|patch|improve|update|revert)"
    r"(?:\(([^)]*)\))?!?:\s*",
    re.IGNORECASE,
)
TRAILING_PR_RE = re.compile(
    r"\s*\((?:(?:fixes|closes|resolves)\s+)?#\d+(?:\s*,\s*#\d+)*\)\s*$",
    re.IGNORECASE,
)
TRAILER_LINE_RE = re.compile(
    r"^(?:co-authored-by|signed-off-by|reviewed-by|acked-by|helped-by|closes|fixes|resolves|see-also|cherry picked from)\b.*$",
    re.IGNORECASE | re.MULTILINE,
)
URL_RE = re.compile(r"https?://\S+", re.IGNORECASE)
FILE_PATH_RE = re.compile(
    r"(?:`[^`\s]*\.(?:py|ts|tsx|js|jsx|rs)`|"
    r"\b(?:[\w.-]+/)+[\w.-]+\.(?:py|ts|tsx|js|jsx|rs)\b|"
    r"\b[\w-]+\.(?:py|ts|tsx|js|jsx|rs)\b)",
    re.IGNORECASE,
)

STOPWORDS = frozenset(
    {
        "a", "an", "the", "and", "or", "but", "if", "then", "else", "when", "where",
        "while", "for", "from", "to", "of", "in", "on", "at", "by", "with", "without",
        "as", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had",
        "do", "does", "did", "will", "would", "should", "could", "can", "may", "might",
        "must", "not", "no", "nor", "so", "than", "too", "very", "just", "only", "also",
        "this", "that", "these", "those", "it", "its", "they", "them", "their", "we",
        "our", "you", "your", "all", "any", "both", "each", "more", "most", "other",
        "some", "such", "into", "over", "after", "before", "between", "through", "during",
        "under", "again", "further", "once", "here", "there", "why", "how", "what",
        "which", "who", "whom", "up", "down", "out", "off", "about", "above", "below",
        "fix", "fixed", "fixes", "add", "added", "make", "use", "using", "used", "allow",
        "ensure", "prevent", "avoid", "handle", "support", "instead", "properly",
        "correctly", "now", "new", "old", "non", "one", "two", "via", "per",
    }
)


def norm_rel_path(path: str) -> str:
    p = path.strip().replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return p


def is_test_or_nonsrc_path(path: str) -> bool:
    p = norm_rel_path(path).lower()
    parts = p.split("/")
    if any(seg in TEST_OR_NONSRC_DIR_SEGMENTS for seg in parts[:-1]):
        return True
    name = parts[-1]
    if (
        name.startswith("test_")
        or ".test." in name
        or ".spec." in name
        or name.endswith("_test.py")
        or name.endswith("_test.rs")
        or name.endswith("_tests.rs")
        or name.endswith("_test.ts")
        or name.endswith("_test.js")
        or name in {"conftest.py", "setup.py", "vitest.config.ts", "jest.config.js"}
    ):
        return True
    return False


def split_identifier_tokens(text: str) -> list[str]:
    """Split natural text and code identifiers (camelCase, snake_case, kebab-case)."""
    # Split camelCase boundaries before lowercasing
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", text)
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1 \2", s)
    raw = re.findall(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+", text)
    sub = re.findall(r"[a-zA-Z][a-zA-Z0-9]*", s.replace("_", " "))
    tokens: list[str] = []
    seen: set[str] = set()
    # Keep exact multi-part identifiers first (high specificity), then sub-tokens
    for tok in raw:
        tl = tok.lower().strip("_")
        if len(tl) >= 2 and tl not in STOPWORDS and tl not in seen:
            seen.add(tl)
            tokens.append(tl)
    for tok in sub:
        tl = tok.lower()
        if len(tl) >= 2 and tl not in STOPWORDS and tl not in seen:
            seen.add(tl)
            tokens.append(tl)
    return tokens


def clean_short_query(raw_subject: str) -> tuple[str, str]:
    """Return (short_query_no_prefix, subject_with_scope)."""
    s = LEADING_EMOJI_RE.sub("", raw_subject).strip()
    s = TRAILING_PR_RE.sub("", s).strip()
    m = CONV_PREFIX_RE.match(s)
    if m:
        scope = (m.group(1) or "").strip()
        rest = s[m.end():].strip()
        with_scope = f"{scope}: {rest}" if scope else rest
        short = rest if len(rest) >= 12 else with_scope
        return short, with_scope
    return s, s


def build_full_reports(
    raw_subject: str,
    raw_body: str,
    target_files: list[str],
    max_len: int = 480,
) -> tuple[str, str]:
    """Build (full_report_raw, full_report_redacted) <= max_len chars."""
    _, subj_clean = clean_short_query(raw_subject)
    body = TRAILER_LINE_RE.sub("", raw_body or "")
    body = URL_RE.sub("", body)
    # Remove markdown code fences markers but keep concise text
    body = re.sub(r"```[a-zA-Z0-9_-]*", " ", body)
    body = re.sub(r"\s+", " ", body).strip()
    if body:
        full_raw = f"{subj_clean}. {body}"
    else:
        full_raw = subj_clean
    if len(full_raw) > max_len:
        full_raw = full_raw[:max_len].rsplit(" ", 1)[0].strip()

    # Redact explicit file paths & bare ground-truth filenames
    redacted = FILE_PATH_RE.sub(" ", full_raw)
    for tf in target_files:
        base = Path(tf).name
        if len(base) >= 4:
            redacted = re.sub(re.escape(base), " ", redacted, flags=re.IGNORECASE)
    redacted = re.sub(r"\s+", " ", redacted).strip()
    if len(redacted) < 12:
        redacted = subj_clean
    if len(redacted) > max_len:
        redacted = redacted[:max_len].rsplit(" ", 1)[0].strip()
    return full_raw, redacted


def mine_commits_for_repo(
    repo_name: str,
    repo_path: Path,
    expected_sha: str,
    max_commits: int = 30,
) -> list[dict[str, Any]]:
    """Deterministically mine up to max_commits real commits from git history."""
    head = subprocess.run(
        ["git", "-C", str(repo_path), "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    if expected_sha and head != expected_sha:
        raise RuntimeError(f"{repo_name}: HEAD {head} != manifest {expected_sha}")

    tracked = {
        norm_rel_path(line)
        for line in subprocess.run(
            ["git", "-C", str(repo_path), "ls-files"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=True,
        ).stdout.splitlines()
        if line.strip()
    }

    log_out = subprocess.run(
        [
            "git",
            "-C",
            str(repo_path),
            "log",
            "--no-merges",
            "--format=%x1e%H%x1f%s%x1f%b%x1f",
            "--name-only",
        ],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    ).stdout

    bug_candidates: list[dict[str, Any]] = []
    other_candidates: list[dict[str, Any]] = []
    seen_queries: set[str] = set()

    for rec in log_out.split("\x1e"):
        rec = rec.strip()
        if not rec:
            continue
        parts = rec.split("\x1f")
        if len(parts) < 4:
            continue
        sha = parts[0].strip()
        subject = parts[1].strip()
        body = parts[2].strip()
        files_raw = parts[3].strip()

        if len(subject) < 20 or SKIP_SUBJECT_RE.search(subject):
            continue

        all_touched = [norm_rel_path(f) for f in files_raw.splitlines() if f.strip()]
        if not all_touched or len(all_touched) > 15:
            continue

        code_files = [
            f
            for f in dict.fromkeys(all_touched)
            if Path(f).suffix.lower() in CODE_EXTS and f in tracked
        ]
        source_files = [f for f in code_files if not is_test_or_nonsrc_path(f)]
        if not (1 <= len(source_files) <= 5):
            continue

        short_q, subj_with_scope = clean_short_query(subject)
        if len(short_q) < 12:
            continue
        q_key = short_q.lower()
        if q_key in seen_queries:
            continue
        seen_queries.add(q_key)

        full_raw, full_redacted = build_full_reports(subject, body, source_files)
        is_bug = bool(BUG_FIX_RE.search(subject))

        entry = {
            "task_id": f"{repo_name}:{sha[:10]}",
            "repo": repo_name,
            "commit": sha,
            "is_bug_fix": is_bug,
            "raw_subject": subject,
            "subject_with_scope": subj_with_scope,
            "short_query": short_q,
            "full_report_raw": full_raw,
            "full_report_redacted": full_redacted,
            "has_body": len(body) >= 30,
            "had_filename_in_raw": full_raw != full_redacted,
            "source_files": source_files,
            "all_code_files": code_files,
        }
        if is_bug:
            bug_candidates.append(entry)
        else:
            other_candidates.append(entry)

    selected = (bug_candidates + other_candidates)[:max_commits]
    return selected


# ---------------------------------------------------------------------------
# Lightweight stdlib-only MCP stdio client (no psutil dependency)
# ---------------------------------------------------------------------------


class StdioMcpClient:
    def __init__(
        self,
        cmd: list[str],
        cwd: Path,
        env: dict[str, str],
        protocol_version: str = "2025-11-25",
    ):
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
        resp, _ = self.request(
            "initialize",
            {
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": {"name": "indep-retrieval-bench", "version": "1.0"},
            },
            timeout=60.0,
        )
        if not resp or "result" not in resp:
            raise RuntimeError(
                f"MCP initialize failed for {cmd}: resp={resp} stderr={self.stderr_tail()}"
            )
        self.notify("notifications/initialized")

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr_lines.append(line)

    def stderr_tail(self, n: int = 20) -> str:
        return b"".join(self.stderr_lines[-n:]).decode("utf-8", errors="replace")

    def _write(self, obj: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write((json.dumps(obj) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def _readline(self, timeout: float) -> dict[str, Any] | None:
        assert self.proc.stdout is not None
        box: list[bytes] = []

        def _read() -> None:
            box.append(self.proc.stdout.readline())

        t = threading.Thread(target=_read, daemon=True)
        t.start()
        t.join(timeout)
        if not box or not box[0]:
            return None
        return json.loads(box[0].decode("utf-8", errors="replace"))

    def notify(self, method: str, params: dict[str, Any] | None = None) -> None:
        msg: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self._write(msg)

    def request(
        self, method: str, params: dict[str, Any] | None = None, timeout: float = 300.0
    ) -> tuple[dict[str, Any] | None, float]:
        self._next_id += 1
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": self._next_id, "method": method}
        if params is not None:
            msg["params"] = params
        t0 = time.perf_counter()
        self._write(msg)
        resp = self._readline(timeout)
        return resp, time.perf_counter() - t0

    def call_tool(
        self, name: str, arguments: dict[str, Any], timeout: float = 300.0
    ) -> tuple[Any, str, float, bool]:
        resp, elapsed = self.request(
            "tools/call", {"name": name, "arguments": arguments}, timeout=timeout
        )
        if resp is None or "result" not in resp:
            return None, json.dumps(resp), elapsed, True
        res = resp["result"]
        content = res.get("content") or []
        text = content[0].get("text", "") if content else ""
        try:
            payload = json.loads(text)
        except ValueError:
            payload = None
        return payload, text, elapsed, bool(res.get("isError"))

    def close(self) -> None:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)
        self._stderr_thread.join(timeout=3)
        for s in (self.proc.stdout, self.proc.stderr):
            try:
                if s:
                    s.close()
            except OSError:
                pass


# ---------------------------------------------------------------------------
# Competitor runners (each returns index_s and per-query {files, latency_ms})
# ---------------------------------------------------------------------------


def make_isolated_env(base_dir: Path) -> dict[str, str]:
    env = dict(os.environ)
    for sub, var in (
        ("local", "LOCALAPPDATA"),
        ("roaming", "APPDATA"),
        ("home", "USERPROFILE"),
        ("home", "HOME"),
        ("xdg_cache", "XDG_CACHE_HOME"),
        ("xdg_data", "XDG_DATA_HOME"),
    ):
        d = base_dir / sub
        d.mkdir(parents=True, exist_ok=True)
        env[var] = str(d)
    env["PYTHONUTF8"] = "1"
    return env


def run_codaris_repo(
    codaris_exe: Path,
    repo_path: Path,
    state_dir: Path,
    queries: list[str],
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Run both codaris_rank and codaris_context on the same warm MCP index."""
    shutil.rmtree(state_dir, ignore_errors=True)
    env = make_isolated_env(state_dir)

    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(codaris_exe), "index"],
        cwd=str(repo_path),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=600,
    )
    index_s = time.perf_counter() - t0
    if proc.returncode != 0:
        raise RuntimeError(f"codaris index failed on {repo_path}: {proc.stderr[-600:]}")

    client = StdioMcpClient(
        [str(codaris_exe), "mcp"], cwd=repo_path, env=env, protocol_version="2025-11-25"
    )
    rank_rows: list[dict[str, Any]] = []
    ctx_rows: list[dict[str, Any]] = []
    try:
        # Warmup one call (not scored) so lazy caches are warm like other systems
        client.call_tool("codaris_rank", {"query": "warmup", "limit": 8})
        client.call_tool(
            "codaris_context", {"task": "warmup", "budget_tokens": 2000, "format": "json"}
        )

        for q in queries:
            q_rank = q[:500]
            payload, text, secs, is_err = client.call_tool(
                "codaris_rank", {"query": q_rank, "limit": 32}
            )
            if is_err or not isinstance(payload, dict):
                rank_rows.append({"files": [], "latency_ms": secs * 1000.0, "error": text[:200]})
            else:
                hits = payload.get("hits") or []
                files = list(dict.fromkeys(norm_rel_path(h["path"]) for h in hits if h.get("path")))
                rank_rows.append({"files": files, "latency_ms": secs * 1000.0})

            payload2, text2, secs2, is_err2 = client.call_tool(
                "codaris_context",
                {"task": q, "budget_tokens": 8000, "format": "json"},
            )
            if is_err2 or not isinstance(payload2, dict):
                ctx_rows.append({"files": [], "latency_ms": secs2 * 1000.0, "error": text2[:200]})
            else:
                ranked = payload2.get("ranked") or []
                evidence = payload2.get("evidence") or []
                files2 = list(
                    dict.fromkeys(
                        [norm_rel_path(p) for p in ranked if isinstance(p, str)]
                        + [norm_rel_path(e["path"]) for e in evidence if e.get("path")]
                    )
                )
                ctx_rows.append(
                    {
                        "files": files2,
                        "latency_ms": secs2 * 1000.0,
                        "intent": payload2.get("intent"),
                    }
                )
    finally:
        client.close()

    return (
        {"index_s": round(index_s, 3), "rows": rank_rows},
        {"index_s": round(index_s, 3), "rows": ctx_rows},
    )


SEMBLE_SUBPROCESS_SCRIPT = r"""
import inspect, json, os, sys, time
from pathlib import Path
import pathspec

# Compatibility shim for pathspec 0.12.x with semble 0.9.2 (which passes backend="simple")
if "backend" not in inspect.signature(pathspec.GitIgnoreSpec.from_lines).parameters:
    _orig_from_lines = pathspec.GitIgnoreSpec.from_lines.__func__
    @classmethod
    def _compat_from_lines(cls, lines, *args, **kwargs):
        kwargs.pop("backend", None)
        return _orig_from_lines(cls, lines, *args, **kwargs)
    pathspec.GitIgnoreSpec.from_lines = _compat_from_lines

from semble import SembleIndex

repo = Path(sys.argv[1])
queries = json.load(sys.stdin)

t0 = time.perf_counter()
index = SembleIndex.from_path(repo)
index_s = time.perf_counter() - t0

# Warmup
index.search("warmup", top_k=10)

rows = []
for q in queries:
    t1 = time.perf_counter()
    res = index.search(q, top_k=50)
    elapsed_ms = (time.perf_counter() - t1) * 1000.0
    files = list(dict.fromkeys(r.chunk.file_path.replace("\\", "/").lstrip("./") for r in res))
    rows.append({"files": files, "latency_ms": elapsed_ms})

print(json.dumps({"index_s": round(index_s, 3), "rows": rows}))
"""


def run_semble_repo(
    semble_python: Path,
    repo_path: Path,
    cache_dir: Path,
    queries: list[str],
) -> dict[str, Any]:
    cache_dir.mkdir(parents=True, exist_ok=True)
    env = dict(
        os.environ,
        SEMBLE_CACHE_LOCATION=str(cache_dir),
        PYTHONUTF8="1",
    )
    proc = subprocess.run(
        [str(semble_python), "-c", SEMBLE_SUBPROCESS_SCRIPT, str(repo_path)],
        env=env,
        input=json.dumps(queries),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=600,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"Semble failed on {repo_path} (rc={proc.returncode}): {proc.stderr[-1000:]}"
        )
    lines = [l for l in proc.stdout.splitlines() if l.strip()]
    return json.loads(lines[-1])


def _extract_cbm_files(payload: Any, mode: str) -> list[str]:
    if not isinstance(payload, dict):
        return []
    if mode == "semantic":
        block = payload.get("semantic") or {}
    else:
        block = payload
    cols = block.get("cols") or []
    rows = block.get("rows") or []
    if "file" not in cols:
        return []
    fidx = cols.index("file")
    out: list[str] = []
    seen: set[str] = set()
    for row in rows:
        if isinstance(row, list) and len(row) > fidx and isinstance(row[fidx], str):
            p = norm_rel_path(row[fidx])
            if p and p not in seen:
                seen.add(p)
                out.append(p)
    return out


def run_cbm_repo(
    cbm_exe: Path,
    repo_path: Path,
    state_dir: Path,
    queries: list[str],
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Run codebase-memory-mcp v0.13.0 (`search_graph` BM25 and `semantic_query`)."""
    shutil.rmtree(state_dir, ignore_errors=True)
    cache_dir = state_dir / "cache"
    runtime_dir = state_dir / "runtime"
    cache_dir.mkdir(parents=True, exist_ok=True)
    runtime_dir.mkdir(parents=True, exist_ok=True)
    env = dict(
        os.environ,
        CBM_CACHE_DIR=str(cache_dir),
        CBM_RUNTIME_DIR=str(runtime_dir),
    )

    client = StdioMcpClient(
        [str(cbm_exe)], cwd=repo_path, env=env, protocol_version="2024-11-05"
    )
    bm25_rows: list[dict[str, Any]] = []
    sem_rows: list[dict[str, Any]] = []
    try:
        t0 = time.perf_counter()
        idx_payload, idx_text, _, idx_err = client.call_tool(
            "index_repository",
            {"repo_path": str(repo_path), "mode": "full", "persistence": False},
            timeout=600.0,
        )
        index_s = time.perf_counter() - t0
        if idx_err or not isinstance(idx_payload, dict) or not idx_payload.get("project"):
            raise RuntimeError(
                f"CBM index_repository failed on {repo_path}: {idx_text[:500]}"
            )
        project_name = idx_payload["project"]

        # Warmup
        client.call_tool(
            "search_graph",
            {"project": project_name, "query": "warmup", "limit": 10, "format": "json"},
        )

        for q in queries:
            # 1) BM25 full-text search_graph
            payload, text, secs, is_err = client.call_tool(
                "search_graph",
                {"project": project_name, "query": q, "limit": 50, "format": "json"},
            )
            if is_err:
                # Fair retry with punctuation cleaned if FTS syntax choked
                clean_q = " ".join(re.findall(r"[A-Za-z0-9_]+", q))
                if clean_q:
                    payload, text, secs2, is_err = client.call_tool(
                        "search_graph",
                        {
                            "project": project_name,
                            "query": clean_q,
                            "limit": 50,
                            "format": "json",
                        },
                    )
                    secs += secs2
            files = _extract_cbm_files(payload, "bm25") if not is_err else []
            bm25_rows.append({"files": files, "latency_ms": secs * 1000.0})

            # 2) semantic_query search_graph (keywords)
            kws = split_identifier_tokens(q)[:12]
            if kws:
                p_sem, _, secs_sem, err_sem = client.call_tool(
                    "search_graph",
                    {
                        "project": project_name,
                        "semantic_query": kws,
                        "semantic_limit": 50,
                        "format": "json",
                    },
                )
                sem_files = _extract_cbm_files(p_sem, "semantic") if not err_sem else []
            else:
                secs_sem = 0.0
                sem_files = []
            sem_rows.append({"files": sem_files, "latency_ms": secs_sem * 1000.0})
    finally:
        client.close()

    return (
        {"index_s": round(index_s, 3), "rows": bm25_rows},
        {"index_s": round(index_s, 3), "rows": sem_rows},
    )


def _git_tracked_files(repo_path: Path) -> set[str]:
    out = subprocess.run(
        ["git", "-C", str(repo_path), "ls-files"],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    ).stdout
    return {norm_rel_path(line) for line in out.splitlines() if line.strip()}


def run_ripgrep_bm25_repo(
    rg_exe: Path,
    repo_path: Path,
    queries: list[str],
) -> dict[str, Any]:
    """Strong independent grep-agent baseline: ripgrep multi-term IDF/BM25 ranking."""
    # Pre-scan git-tracked files and sizes (excludes any untracked benchmark artifacts)
    t0 = time.perf_counter()
    tracked_set = _git_tracked_files(repo_path)
    fl = subprocess.run(
        [str(rg_exe), "--files", "--glob=!graphify-out/**", "."],
        cwd=str(repo_path),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    )
    all_files = [
        p
        for line in fl.stdout.splitlines()
        if line.strip() and (p := norm_rel_path(line)) in tracked_set
    ]
    file_sizes: dict[str, int] = {}
    file_path_tokens: dict[str, set[str]] = {}
    for f in all_files:
        try:
            file_sizes[f] = max(1, (repo_path / f).stat().st_size)
        except OSError:
            file_sizes[f] = 1024
        file_path_tokens[f] = set(split_identifier_tokens(f))
    n_docs = max(1, len(all_files))
    avg_dl = sum(file_sizes.values()) / n_docs
    index_s = time.perf_counter() - t0

    rows: list[dict[str, Any]] = []
    k1, b = 1.2, 0.75

    for q in queries:
        tq0 = time.perf_counter()
        terms = split_identifier_tokens(q)[:10]
        scores: defaultdict[str, float] = defaultdict(float)
        matched_terms: defaultdict[str, int] = defaultdict(int)

        for term in terms:
            # Real ripgrep fixed-string case-insensitive match counts per file
            proc = subprocess.run(
                [
                    str(rg_exe),
                    "--count-matches",
                    "--ignore-case",
                    "--fixed-strings",
                    "--glob=!graphify-out/**",
                    "--",
                    term,
                    ".",
                ],
                cwd=str(repo_path),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            if proc.returncode not in (0, 1):
                continue
            tf_map: dict[str, int] = {}
            for line in proc.stdout.splitlines():
                sep = line.rfind(":")
                if sep <= 0:
                    continue
                fp = norm_rel_path(line[:sep])
                if fp not in tracked_set:
                    continue
                try:
                    cnt = int(line[sep + 1:])
                except ValueError:
                    continue
                if cnt > 0:
                    tf_map[fp] = cnt

            df = len(tf_map)
            if df == 0:
                continue
            idf = math.log((n_docs - df + 0.5) / (df + 0.5) + 1.0)
            for fp, tf in tf_map.items():
                dl = file_sizes.get(fp, avg_dl)
                bm25 = idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / avg_dl))
                scores[fp] += bm25
                matched_terms[fp] += 1

        # Modest path-token bonus + multi-term coverage bonus (like a smart grep agent)
        if terms:
            term_set = set(terms)
            for fp in list(scores.keys()):
                ptoks = file_path_tokens.get(fp)
                if ptoks:
                    overlap = len(term_set & ptoks)
                    if overlap:
                        scores[fp] += 1.5 * overlap
                # Coverage boost: reward files matching more distinct query terms
                scores[fp] *= 1.0 + 0.15 * matched_terms[fp]

        ranked = [fp for fp, _ in sorted(scores.items(), key=lambda kv: (-kv[1], kv[0]))[:50]]
        elapsed_ms = (time.perf_counter() - tq0) * 1000.0
        rows.append({"files": ranked, "latency_ms": elapsed_ms})

    return {"index_s": round(index_s, 3), "rows": rows}


def run_ctags_symbol_rank_repo(
    repo_path: Path,
    queries: list[str],
) -> dict[str, Any]:
    """Rank files by Universal Ctags symbol definitions + path token BM25."""
    t0 = time.perf_counter()
    tracked_set = _git_tracked_files(repo_path)
    proc = subprocess.run(
        [
            "ctags",
            "--output-format=json",
            "--fields=+nKS",
            "-R",
            "--exclude=.git",
            "--exclude=node_modules",
            "--exclude=dist",
            "--exclude=build",
            "--exclude=target",
            "--exclude=.venv",
            "--exclude=graphify-out",
            ".",
        ],
        cwd=str(repo_path),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
        timeout=300,
    )

    doc_tokens: defaultdict[str, Counter[str]] = defaultdict(Counter)
    doc_exact_syms: defaultdict[str, set[str]] = defaultdict(set)

    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line or not line.startswith("{"):
            continue
        try:
            tag = json.loads(line)
        except ValueError:
            continue
        fp = norm_rel_path(tag.get("path", ""))
        name = tag.get("name", "")
        if not fp or not name or fp not in tracked_set:
            continue
        doc_exact_syms[fp].add(name.lower())
        for tok in split_identifier_tokens(name):
            doc_tokens[fp][tok] += 2
        scope = tag.get("scope", "")
        if scope:
            for tok in split_identifier_tokens(scope):
                doc_tokens[fp][tok] += 1

    # Add file path tokens for every file discovered by ctags
    for fp in list(doc_tokens.keys()):
        for tok in split_identifier_tokens(fp):
            doc_tokens[fp][tok] += 1

    n_docs = max(1, len(doc_tokens))
    doc_len = {fp: sum(cnt.values()) for fp, cnt in doc_tokens.items()}
    avg_dl = (sum(doc_len.values()) / n_docs) if doc_len else 1.0
    postings: defaultdict[str, list[tuple[str, int]]] = defaultdict(list)
    for fp, cnt in doc_tokens.items():
        for tok, tf in cnt.items():
            postings[tok].append((fp, tf))
    index_s = time.perf_counter() - t0

    rows: list[dict[str, Any]] = []
    k1, b = 1.2, 0.75
    for q in queries:
        tq0 = time.perf_counter()
        terms = split_identifier_tokens(q)[:14]
        raw_idents = {m.lower() for m in re.findall(r"[A-Za-z_][A-Za-z0-9_]{2,}", q)}
        scores: defaultdict[str, float] = defaultdict(float)

        for term in terms:
            plist = postings.get(term)
            if not plist:
                continue
            df = len(plist)
            idf = math.log((n_docs - df + 0.5) / (df + 0.5) + 1.0)
            for fp, tf in plist:
                dl = doc_len[fp]
                scores[fp] += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / avg_dl))

        # Exact symbol name match boost
        for fp in list(scores.keys()):
            exact_hits = len(raw_idents & doc_exact_syms[fp])
            if exact_hits:
                scores[fp] += 3.0 * exact_hits

        ranked = [fp for fp, _ in sorted(scores.items(), key=lambda kv: (-kv[1], kv[0]))[:50]]
        elapsed_ms = (time.perf_counter() - tq0) * 1000.0
        rows.append({"files": ranked, "latency_ms": elapsed_ms})

    return {"index_s": round(index_s, 3), "rows": rows}


# ---------------------------------------------------------------------------
# Metrics, Paired Bootstrap CIs, Win/Tie/Loss, Failure Analysis
# ---------------------------------------------------------------------------


def score_ranking(ranked_files: list[str], targets: list[str]) -> dict[str, Any]:
    target_set = {norm_rel_path(t) for t in targets}
    ranks: list[int] = []
    seen_targets: set[str] = set()
    for i, fp in enumerate(ranked_files, start=1):
        np = norm_rel_path(fp)
        if np in target_set and np not in seen_targets:
            seen_targets.add(np)
            ranks.append(i)
    first_rank = min(ranks) if ranks else None
    hit1 = 1.0 if (first_rank is not None and first_rank <= 1) else 0.0
    hit3 = 1.0 if (first_rank is not None and first_rank <= 3) else 0.0
    hit5 = 1.0 if (first_rank is not None and first_rank <= 5) else 0.0
    hit10 = 1.0 if (first_rank is not None and first_rank <= 10) else 0.0
    mrr10 = (1.0 / first_rank) if (first_rank is not None and first_rank <= 10) else 0.0
    gains = [r for r in ranks if r <= 10]
    ideal = sum(1.0 / math.log2(i + 2) for i in range(min(10, len(target_set))))
    ndcg10 = (sum(1.0 / math.log2(r + 1) for r in gains) / ideal) if ideal > 0 else 0.0
    recall10 = len(gains) / len(target_set) if target_set else 0.0
    return {
        "hit@1": hit1,
        "hit@3": hit3,
        "hit@5": hit5,
        "hit@10": hit10,
        "mrr@10": mrr10,
        "ndcg@10": ndcg10,
        "recall@10": recall10,
        "first_rank": first_rank,
    }


def latency_summary(ms_values: list[float]) -> dict[str, float]:
    if not ms_values:
        return {"p50_ms": 0.0, "p95_ms": 0.0, "mean_ms": 0.0}
    s = sorted(ms_values)
    p50 = statistics.median(s)
    idx95 = min(len(s) - 1, int(math.ceil(0.95 * len(s))) - 1)
    return {
        "p50_ms": round(p50, 2),
        "p95_ms": round(s[idx95], 2),
        "mean_ms": round(sum(s) / len(s), 2),
    }


def aggregate_metrics(
    task_scores: list[dict[str, Any]], latencies_ms: list[float]
) -> dict[str, Any]:
    n = len(task_scores)
    if n == 0:
        return {"n": 0}
    out: dict[str, Any] = {"n": n}
    for key in ("hit@1", "hit@3", "hit@5", "hit@10", "mrr@10", "ndcg@10", "recall@10"):
        out[key] = round(sum(r[key] for r in task_scores) / n, 4)
    out["latency"] = latency_summary(latencies_ms)
    return out


def paired_bootstrap_ci(
    vals_a: list[float],
    vals_b: list[float],
    n_resamples: int = 1000,
    seed: int = 20261229,
) -> dict[str, float]:
    assert len(vals_a) == len(vals_b)
    n = len(vals_a)
    if n == 0:
        return {"diff": 0.0, "ci95_low": 0.0, "ci95_high": 0.0, "p_a_gt_b": 0.5}
    diffs = [a - b for a, b in zip(vals_a, vals_b)]
    obs = sum(diffs) / n
    rng = random.Random(seed)
    samples: list[float] = []
    for _ in range(n_resamples):
        total = 0.0
        for _ in range(n):
            total += diffs[rng.randrange(n)]
        samples.append(total / n)
    samples.sort()
    lo = samples[int(0.025 * n_resamples)]
    hi = samples[min(n_resamples - 1, int(0.975 * n_resamples))]
    p_gt = sum(1 for x in samples if x > 0.0) / n_resamples
    return {
        "diff": round(obs, 4),
        "ci95_low": round(lo, 4),
        "ci95_high": round(hi, 4),
        "p_a_gt_b": round(p_gt, 4),
    }


def win_tie_loss(vals_a: list[float], vals_b: list[float], eps: float = 1e-9) -> dict[str, int]:
    wins = ties = losses = 0
    for a, b in zip(vals_a, vals_b):
        if a > b + eps:
            wins += 1
        elif b > a + eps:
            losses += 1
        else:
            ties += 1
    return {"wins": wins, "ties": ties, "losses": losses}


def classify_failure_reasons(
    task: dict[str, Any],
    query_text: str,
    codaris_files: list[str],
    codaris_first: int | None,
    competitor_ranks: dict[str, int | None],
) -> list[str]:
    reasons: list[str] = []
    targets = set(task["source_files"])
    top3 = codaris_files[:3]
    top5 = codaris_files[:5]

    # 1. Test files or docs/examples outranking source files
    if any(is_test_or_nonsrc_path(p) for p in top3):
        # Check if filtering out test/docs would have placed target in top 3
        src_only = [p for p in codaris_files if not is_test_or_nonsrc_path(p)]
        src_rank = next((i + 1 for i, p in enumerate(src_only) if p in targets), None)
        if src_rank is not None and (codaris_first is None or src_rank < codaris_first):
            reasons.append(f"test_or_docs_outranking_source(src_only_rank={src_rank})")
        else:
            reasons.append("test_or_docs_in_top3")

    # 2. Check lexical overlap between query tokens and target path tokens
    q_toks = set(split_identifier_tokens(query_text))
    t_path_toks = set()
    for t in targets:
        t_path_toks.update(split_identifier_tokens(t))
    overlap = q_toks & t_path_toks

    sem_r = competitor_ranks.get("semble")
    rg_r = competitor_ranks.get("ripgrep_bm25")
    cbm_r = competitor_ranks.get("codebase_memory_mcp")

    if sem_r is not None and sem_r <= 3 and (rg_r is None or rg_r > 5):
        reasons.append("vocabulary_mismatch_dense_embedding_win")
    elif not overlap:
        reasons.append("zero_path_token_overlap")

    # 3. Long / noisy query
    if len(query_text) > 120 or len(q_toks) >= 12:
        reasons.append("long_or_noisy_query_tokens")

    # 4. Monorepo / barrel / nested package structure
    if any("/packages/" in ("/" + t) or t.endswith("/index.ts") or t.endswith("/mod.rs") for t in targets):
        reasons.append("monorepo_or_barrel_path")

    # 5. Codaris missed while lexical grep/CBM found it (identifier/exact-term/ranking weight issue)
    if (rg_r is not None and rg_r <= 3) or (cbm_r is not None and cbm_r <= 3):
        reasons.append("lexical_ranking_miss_vs_grep_or_cbm")

    if not codaris_files:
        reasons.append("zero_results_returned")
    elif codaris_first is None:
        reasons.append("target_outside_top_k")

    if not reasons:
        reasons.append("other_ranking_inversion")
    return reasons


# ---------------------------------------------------------------------------
# Main Orchestrator
# ---------------------------------------------------------------------------

SYSTEMS = [
    "codaris_rank",
    "codaris_context",
    "semble",
    "codebase_memory_mcp",
    "codebase_memory_mcp_sem",
    "ripgrep_bm25",
    "ctags_symbol_rank",
]


def evaluate_query_suite(
    suite_name: str,
    tasks: list[dict[str, Any]],
    per_system_rows: dict[str, list[dict[str, Any]]],
) -> dict[str, Any]:
    """Compute pooled, per-repo, bootstrap CIs, win/tie/loss, and failure analysis."""
    n = len(tasks)
    repos = sorted({t["repo"] for t in tasks})

    # Score every (system, task) against source_files (primary) and all_code_files (secondary)
    scores_src: dict[str, list[dict[str, Any]]] = {s: [] for s in SYSTEMS}
    scores_src_filtered: dict[str, list[dict[str, Any]]] = {s: [] for s in SYSTEMS}
    scores_all: dict[str, list[dict[str, Any]]] = {s: [] for s in SYSTEMS}
    latencies: dict[str, list[float]] = {s: [] for s in SYSTEMS}

    for i, task in enumerate(tasks):
        for s in SYSTEMS:
            row = per_system_rows[s][i]
            files = row["files"]
            scores_src[s].append(score_ranking(files, task["source_files"]))
            files_no_test = [p for p in files if not is_test_or_nonsrc_path(p)]
            scores_src_filtered[s].append(score_ranking(files_no_test, task["source_files"]))
            scores_all[s].append(score_ranking(files, task["all_code_files"]))
            latencies[s].append(float(row["latency_ms"]))

    pooled: dict[str, Any] = {}
    pooled_src_only_filtered: dict[str, Any] = {}
    pooled_all_code_files: dict[str, Any] = {}
    by_repo: dict[str, dict[str, Any]] = {r: {} for r in repos}

    for s in SYSTEMS:
        pooled[s] = aggregate_metrics(scores_src[s], latencies[s])
        pooled_src_only_filtered[s] = aggregate_metrics(scores_src_filtered[s], latencies[s])
        pooled_all_code_files[s] = aggregate_metrics(scores_all[s], latencies[s])
        for r in repos:
            idxs = [i for i, t in enumerate(tasks) if t["repo"] == r]
            by_repo[r][s] = aggregate_metrics(
                [scores_src[s][i] for i in idxs],
                [latencies[s][i] for i in idxs],
            )

    # Paired bootstrap 95% CIs (Codaris variants vs each competitor)
    comparisons: dict[str, Any] = {}
    competitors = [
        "semble",
        "ripgrep_bm25",
        "codebase_memory_mcp",
        "codebase_memory_mcp_sem",
        "ctags_symbol_rank",
    ]
    for cod_sys in ("codaris_context", "codaris_rank"):
        for comp in competitors:
            pair_key = f"{cod_sys}_vs_{comp}"
            comparisons[pair_key] = {
                "bootstrap_95ci": {
                    m: paired_bootstrap_ci(
                        [r[m] for r in scores_src[cod_sys]],
                        [r[m] for r in scores_src[comp]],
                        n_resamples=1000,
                        seed=20261229,
                    )
                    for m in ("hit@1", "hit@5", "mrr@10", "ndcg@10")
                },
                "win_tie_loss_mrr10": win_tie_loss(
                    [r["mrr@10"] for r in scores_src[cod_sys]],
                    [r["mrr@10"] for r in scores_src[comp]],
                ),
                "win_tie_loss_hit1": win_tie_loss(
                    [r["hit@1"] for r in scores_src[cod_sys]],
                    [r["hit@1"] for r in scores_src[comp]],
                ),
            }

    # Deep failure analysis: tasks where Semble, ripgrep_bm25, or CBM hit top-3 (prefer #1)
    # while Codaris (`codaris_context` AND/OR `codaris_rank`) missed (rank > 3 or None).
    failures: list[dict[str, Any]] = []
    reason_counts: Counter[str] = Counter()
    query_field = suite_name
    for i, task in enumerate(tasks):
        cc_r = scores_src["codaris_context"][i]["first_rank"]
        cr_r = scores_src["codaris_rank"][i]["first_rank"]
        sem_r = scores_src["semble"][i]["first_rank"]
        rg_r = scores_src["ripgrep_bm25"][i]["first_rank"]
        cbm_r = scores_src["codebase_memory_mcp"][i]["first_rank"]
        cbms_r = scores_src["codebase_memory_mcp_sem"][i]["first_rank"]

        comp_ranks = {
            "semble": sem_r,
            "ripgrep_bm25": rg_r,
            "codebase_memory_mcp": cbm_r,
            "codebase_memory_mcp_sem": cbms_r,
        }
        best_comp_rank = min((r for r in comp_ranks.values() if r is not None), default=None)
        cod_best = min((r for r in (cc_r, cr_r) if r is not None), default=None)

        # Codaris missed (neither codaris_context nor codaris_rank got top 3, OR codaris_context > 3)
        if best_comp_rank is not None and best_comp_rank <= 3 and (cc_r is None or cc_r > 3):
            q_text = task[query_field]
            reasons = classify_failure_reasons(
                task, q_text, per_system_rows["codaris_context"][i]["files"], cc_r, comp_ranks
            )
            for r_tag in reasons:
                reason_counts[r_tag.split("(")[0]] += 1
            # Severity score: prioritize cases where competitor ranked #1 and both Codaris tools missed badly
            cod_mrr_best = max(
                scores_src["codaris_context"][i]["mrr@10"],
                scores_src["codaris_rank"][i]["mrr@10"],
            )
            comp_mrr_best = max(
                scores_src[c][i]["mrr@10"]
                for c in ("semble", "ripgrep_bm25", "codebase_memory_mcp", "codebase_memory_mcp_sem")
            )
            gap = comp_mrr_best - cod_mrr_best
            failures.append(
                {
                    "task_id": task["task_id"],
                    "repo": task["repo"],
                    "query": q_text,
                    "source_files": task["source_files"],
                    "mrr_gap": round(gap, 4),
                    "ranks": {
                        "codaris_context": cc_r,
                        "codaris_rank": cr_r,
                        "semble": sem_r,
                        "ripgrep_bm25": rg_r,
                        "codebase_memory_mcp": cbm_r,
                        "codebase_memory_mcp_sem": cbms_r,
                    },
                    "codaris_context_top5": per_system_rows["codaris_context"][i]["files"][:5],
                    "codaris_rank_top5": per_system_rows["codaris_rank"][i]["files"][:5],
                    "semble_top5": per_system_rows["semble"][i]["files"][:5],
                    "ripgrep_bm25_top5": per_system_rows["ripgrep_bm25"][i]["files"][:5],
                    "cbm_top5": per_system_rows["codebase_memory_mcp"][i]["files"][:5],
                    "reasons": reasons,
                }
            )

    failures.sort(
        key=lambda f: (
            -f["mrr_gap"],
            0 if f["ranks"]["codaris_context"] is None else -f["ranks"]["codaris_context"],
            f["task_id"],
        )
    )

    return {
        "suite": suite_name,
        "n_tasks": n,
        "pooled_source_files": pooled,
        "pooled_source_only_filtered": pooled_src_only_filtered,
        "pooled_all_code_files": pooled_all_code_files,
        "by_repo_source_files": by_repo,
        "paired_comparisons": comparisons,
        "failure_analysis": {
            "total_codaris_context_misses_where_competitor_top3": len(failures),
            "reason_frequency": dict(reason_counts.most_common()),
            "top_20_failures": failures[:20],
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--state-dir", type=Path, default=DEFAULT_STATE_DIR)
    parser.add_argument("--codaris-exe", type=Path, default=DEFAULT_CODARIS_EXE)
    parser.add_argument("--rg-exe", type=Path, default=DEFAULT_RG_EXE)
    parser.add_argument("--cbm-exe", type=Path, default=DEFAULT_CBM_EXE)
    parser.add_argument("--semble-python", type=Path, default=DEFAULT_SEMBLE_PYTHON)
    parser.add_argument("--max-per-repo", type=int, default=30)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT_PATH)
    args = parser.parse_args()

    t_start = time.perf_counter()
    manifest = json.loads(args.manifest.read_text(encoding="utf-8-sig"))
    repo_order = ["requests", "ripgrep", "hono", "zod", "xstate", "fastapi"]
    repo_order = [r for r in repo_order if r in manifest] + [
        r for r in manifest if r not in repo_order
    ]

    args.state_dir.mkdir(parents=True, exist_ok=True)

    # 1. Mine ground-truth commits across all 6 repos
    all_tasks: list[dict[str, Any]] = []
    tasks_by_repo: dict[str, list[dict[str, Any]]] = {}
    for repo_name in repo_order:
        info = manifest[repo_name]
        mined = mine_commits_for_repo(
            repo_name, Path(info["path"]), info.get("sha", ""), max_commits=args.max_per_repo
        )
        tasks_by_repo[repo_name] = mined
        all_tasks.extend(mined)
        n_bugs = sum(1 for t in mined if t["is_bug_fix"])
        n_fn = sum(1 for t in mined if t["had_filename_in_raw"])
        print(
            f"[mine] {repo_name:10} tasks={len(mined):2} bugs={n_bugs:2} had_filename_in_raw={n_fn:2}",
            file=sys.stderr,
            flush=True,
        )

    print(
        f"[mine] TOTAL independent real-world tasks mined: {len(all_tasks)}",
        file=sys.stderr,
        flush=True,
    )

    # 2. Run every system once per repo over all unique query strings for that repo
    index_times: dict[str, dict[str, float]] = {s: {} for s in SYSTEMS}
    suite_rows: dict[str, dict[str, list[dict[str, Any]]]] = {
        suite: {s: [] for s in SYSTEMS}
        for suite in ("short_query", "full_report_redacted", "full_report_raw")
    }

    for repo_name in repo_order:
        repo_path = Path(manifest[repo_name]["path"])
        repo_tasks = tasks_by_repo[repo_name]
        # Deduplicate exact query strings across the 3 suites for efficiency,
        # while running each distinct query live on every system!
        unique_queries: list[str] = []
        q_to_idx: dict[str, int] = {}
        for t in repo_tasks:
            for field in ("short_query", "full_report_redacted", "full_report_raw"):
                q = t[field]
                if q not in q_to_idx:
                    q_to_idx[q] = len(unique_queries)
                    unique_queries.append(q)

        print(
            f"\n[repo] === {repo_name} ({len(repo_tasks)} tasks, {len(unique_queries)} unique queries) ===",
            file=sys.stderr,
            flush=True,
        )

        # Codaris (codaris_rank + codaris_context)
        print(f"  -> codaris v0.3.0 ...", file=sys.stderr, flush=True)
        cod_rank_res, cod_ctx_res = run_codaris_repo(
            args.codaris_exe,
            repo_path,
            args.state_dir / "codaris" / repo_name,
            unique_queries,
        )
        index_times["codaris_rank"][repo_name] = cod_rank_res["index_s"]
        index_times["codaris_context"][repo_name] = cod_ctx_res["index_s"]
        print(
            f"     codaris done (index={cod_rank_res['index_s']}s)",
            file=sys.stderr,
            flush=True,
        )

        # Semble 0.9.2
        print(f"  -> semble 0.9.2 ...", file=sys.stderr, flush=True)
        semble_res = run_semble_repo(
            args.semble_python,
            repo_path,
            args.state_dir / "semble_cache",
            unique_queries,
        )
        index_times["semble"][repo_name] = semble_res["index_s"]
        print(
            f"     semble done (index={semble_res['index_s']}s)",
            file=sys.stderr,
            flush=True,
        )

        # codebase-memory-mcp 0.13.0
        print(f"  -> codebase-memory-mcp 0.13.0 ...", file=sys.stderr, flush=True)
        cbm_bm25_res, cbm_sem_res = run_cbm_repo(
            args.cbm_exe,
            repo_path,
            args.state_dir / "cbm" / repo_name,
            unique_queries,
        )
        index_times["codebase_memory_mcp"][repo_name] = cbm_bm25_res["index_s"]
        index_times["codebase_memory_mcp_sem"][repo_name] = cbm_sem_res["index_s"]
        print(
            f"     cbm done (index={cbm_bm25_res['index_s']}s)",
            file=sys.stderr,
            flush=True,
        )

        # ripgrep_bm25
        print(f"  -> ripgrep_bm25 ...", file=sys.stderr, flush=True)
        rg_res = run_ripgrep_bm25_repo(args.rg_exe, repo_path, unique_queries)
        index_times["ripgrep_bm25"][repo_name] = rg_res["index_s"]
        print(
            f"     ripgrep_bm25 done (scan={rg_res['index_s']}s)",
            file=sys.stderr,
            flush=True,
        )

        # ctags_symbol_rank
        print(f"  -> ctags_symbol_rank ...", file=sys.stderr, flush=True)
        ctags_res = run_ctags_symbol_rank_repo(repo_path, unique_queries)
        index_times["ctags_symbol_rank"][repo_name] = ctags_res["index_s"]
        print(
            f"     ctags_symbol_rank done (index={ctags_res['index_s']}s)",
            file=sys.stderr,
            flush=True,
        )

        repo_results = {
            "codaris_rank": cod_rank_res["rows"],
            "codaris_context": cod_ctx_res["rows"],
            "semble": semble_res["rows"],
            "codebase_memory_mcp": cbm_bm25_res["rows"],
            "codebase_memory_mcp_sem": cbm_sem_res["rows"],
            "ripgrep_bm25": rg_res["rows"],
            "ctags_symbol_rank": ctags_res["rows"],
        }

        for t in repo_tasks:
            for field in ("short_query", "full_report_redacted", "full_report_raw"):
                q_idx = q_to_idx[t[field]]
                for s in SYSTEMS:
                    suite_rows[field][s].append(repo_results[s][q_idx])

    # 3. Score all 3 suites
    suites_summary = {
        suite: evaluate_query_suite(suite, all_tasks, suite_rows[suite])
        for suite in ("short_query", "full_report_redacted", "full_report_raw")
    }

    # Build compact per-task ledger for full auditability
    per_task_records: list[dict[str, Any]] = []
    for i, task in enumerate(all_tasks):
        rec = dict(task)
        rec["results"] = {}
        for suite in ("short_query", "full_report_redacted", "full_report_raw"):
            rec["results"][suite] = {
                s: {
                    "score_source_files": score_ranking(
                        suite_rows[suite][s][i]["files"], task["source_files"]
                    ),
                    "latency_ms": round(float(suite_rows[suite][s][i]["latency_ms"]), 2),
                    "top10": suite_rows[suite][s][i]["files"][:10],
                }
                for s in SYSTEMS
            }
        per_task_records.append(rec)

    total_wall_s = round(time.perf_counter() - t_start, 2)

    output = {
        "benchmark": "independent_zero_bias_retrieval_localization",
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "total_wall_seconds": total_wall_s,
        "methodology_notes": {
            "zero_author_queries": True,
            "ground_truth_source": "Real git history commits mined deterministically from 6 pinned public OSS repos",
            "codaris_mode": "Codaris v0.3.0 lexical-only (no dense embedding model bundled with C:\\Tools\\Codaris\\codaris.exe)",
            "semble_mode": "Semble 0.9.2 default hybrid (dense model2vec + sparse index); in-process pathspec 0.12.x backend kwarg compat shim applied",
            "cbm_mode": "codebase-memory-mcp v0.13.0 full graph index (persistence=false); evaluated both `search_graph` BM25 and `semantic_query`",
            "ripgrep_bm25_mode": "ripgrep 16.0.0 multi-term case-insensitive fixed-string counts per file + IDF/BM25 + path token & coverage bonus",
            "ctags_symbol_rank_mode": "Universal Ctags 6.2.1 JSON symbol definitions + scope + path token BM25 + exact symbol boost",
            "primary_target_definition": "source_files (non-test/docs/fixture code files modified by the commit that exist at HEAD)",
            "bootstrap_resamples": 1000,
            "bootstrap_seed": 20261229,
        },
        "corpora": {
            r: {
                "repo": manifest[r]["repo"],
                "sha": manifest[r]["sha"],
                "tracked_files": manifest[r]["tracked_files"],
                "mined_tasks": len(tasks_by_repo[r]),
            }
            for r in repo_order
        },
        "index_times_seconds": index_times,
        "suites": suites_summary,
        "per_task": per_task_records,
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(output, indent=2), encoding="utf-8")
    print(f"\n[done] Saved results to {args.out} in {total_wall_s}s", file=sys.stderr, flush=True)

    # Concise stdout summary table
    for suite in ("short_query", "full_report_redacted", "full_report_raw"):
        print(f"\n=== SUITE: {suite} (n={len(all_tasks)}) ===")
        pooled = suites_summary[suite]["pooled_source_files"]
        print(
            f"{'System':25} {'Hit@1':>7} {'Hit@3':>7} {'Hit@5':>7} {'Hit@10':>7} {'MRR@10':>7} {'NDCG@10':>8} {'p50ms':>7} {'p95ms':>7}"
        )
        for s in SYSTEMS:
            m = pooled[s]
            print(
                f"{s:25} {m['hit@1']:7.4f} {m['hit@3']:7.4f} {m['hit@5']:7.4f} {m['hit@10']:7.4f} "
                f"{m['mrr@10']:7.4f} {m['ndcg@10']:8.4f} {m['latency']['p50_ms']:7.1f} {m['latency']['p95_ms']:7.1f}"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
