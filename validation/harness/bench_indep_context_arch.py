#!/usr/bin/env python3
"""Independent head-to-head benchmark comparing Codaris v0.3.0 against real installed
competitors on:
  1. Token-Budgeted Line & File Recall / Precision on Real Unseen Git Commits
     (500 / 1,000 / 2,000 / 4,000 tokens across 5 repos x 15 commits = 75 commits)
  2. Whole-Repo Context Packing (Repomix default & --compress) vs Targeted Codaris Context
  3. Architecture & Dependency Graph Comparison (Codaris vs Graphify vs Repowise vs CBM)
  4. Staleness & Integrity Safety Test (Live Disk Mutation Audit)

Run with the benchmark venv Python so Semble, Graphify, and Repowise are available:
  C:\\Users\\cenke\\.codaris-bench\\venv\\Scripts\\python.exe validation/harness/bench_indep_context_arch.py
"""
from __future__ import annotations

import ast
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import sys
import threading
import time
from collections import defaultdict
from pathlib import Path
from typing import Any

# ---------------------------------------------------------------------------
# Paths & Constants
# ---------------------------------------------------------------------------
CODARIS_EXE = Path(r"C:\Tools\Codaris\codaris.exe")
RG_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\rg.exe")
CBM_EXE = Path(r"C:\Users\cenke\.codaris-bench\bin\codebase-memory-mcp.exe")
REPOWISE_EXE = Path(r"C:\Users\cenke\.codaris-bench\venv\Scripts\repowise.exe")
REPOMIX_CJS = Path(r"C:\Users\cenke\.codaris-bench\node\node_modules\repomix\bin\repomix.cjs")
CTAGS_EXE = shutil.which("ctags") or "ctags"
MANIFEST_PATH = Path(r"C:\Users\cenke\.codaris-bench\corpora\manifest.json")

RUN_ROOT = Path(r"C:\Users\cenke\.codaris-bench\runs\context_arch")
OUTPUT_JSON = (
    Path(__file__).resolve().parents[2]
    / "validation"
    / "results"
    / "20261229-independent-competitors"
    / "context_architecture.json"
)

BUDGETS = [500, 1000, 2000, 4000]
COMMIT_REPOS = ["requests", "ripgrep", "hono", "zod", "fastapi"]
ALL_REPOS = ["requests", "ripgrep", "hono", "zod", "xstate", "fastapi"]
ARCH_REPOS = ["requests", "zod", "hono", "ripgrep"]
STALE_REPOS = ["requests", "zod"]
COMMITS_PER_REPO = 15

SOURCE_EXTS = {".py", ".rs", ".ts", ".tsx", ".js", ".jsx"}
STOPWORDS = {
    "the", "and", "for", "with", "that", "this", "from", "when", "into", "only",
    "have", "does", "not", "are", "was", "were", "been", "being", "will", "would",
    "could", "should", "can", "may", "might", "must", "shall", "fix", "fixes",
    "fixed", "add", "adds", "added", "update", "updates", "updated", "remove",
    "removes", "removed", "use", "uses", "used", "using", "make", "makes", "made",
    "feat", "chore", "refactor", "test", "tests", "docs", "perf", "style", "build",
    "bump", "merge", "pull", "request", "issue", "allow", "ensure", "handle",
    "support", "avoid", "check", "return", "change", "changes", "more", "less",
    "some", "any", "all", "new", "old", "now", "also", "instead", "without", "after",
    "before", "during", "while", "where", "which", "what", "who", "how", "why",
    "its", "their", "them", "they", "our", "your", "out", "over", "under", "about",
    "between", "through", "against", "same", "other", "than", "then", "just",
    "don", "doesn", "didn", "isn", "aren", "won", "can", "cant", "let", "set", "get",
}


def est_tokens(text: str) -> int:
    """Uniform deterministic token estimator: ceil(len(text) / 4)."""
    if not text:
        return 0
    return (len(text) + 3) // 4


def norm_rel_path(path_str: str, repo_root: Path | None = None) -> str:
    p = path_str.replace("\\", "/").strip()
    if repo_root is not None:
        root_s = str(repo_root).replace("\\", "/").rstrip("/")
        if p.lower().startswith(root_s.lower() + "/"):
            p = p[len(root_s) + 1 :]
    if p.startswith("./"):
        p = p[2:]
    return p


def safe_rmtree(path: Path) -> None:
    if not path.exists():
        return

    def _onerror(func, p, exc_info):
        try:
            os.chmod(p, 0o777)
            func(p)
        except OSError:
            pass

    shutil.rmtree(path, onerror=_onerror)


def copy_repo_isolated(src: Path, dst: Path, include_git: bool = False) -> Path:
    safe_rmtree(dst)
    if include_git:
        shutil.copytree(src, dst)
    else:
        shutil.copytree(src, dst, ignore=shutil.ignore_patterns(".git"))
    return dst


def make_isolated_env(subdir: str) -> dict[str, str]:
    base = RUN_ROOT / subdir
    local_app = base / "localappdata"
    home_dir = base / "home"
    cbm_cache = base / "cbm_cache"
    cbm_rt = base / "cbm_rt"
    semble_cache = base / "semble_cache"
    for d in (local_app, home_dir, cbm_cache, cbm_rt, semble_cache):
        d.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["LOCALAPPDATA"] = str(local_app)
    env["CBM_CACHE_DIR"] = str(cbm_cache)
    env["CBM_RUNTIME_DIR"] = str(cbm_rt)
    env["SEMBLE_CACHE_LOCATION"] = str(semble_cache)
    return env


# ---------------------------------------------------------------------------
# Minimal Zero-Dep MCP JSON-RPC Stdio Client
# ---------------------------------------------------------------------------
class SimpleMcpClient:
    def __init__(
        self,
        cmd: list[str],
        cwd: Path,
        env: dict[str, str],
        protocol_version: str = "2025-11-25",
    ):
        self.cmd = cmd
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
                "clientInfo": {"name": "codaris-indep-bench", "version": "1.0"},
            },
            timeout=60.0,
        )
        if resp is None or "error" in resp:
            raise RuntimeError(
                f"MCP initialize failed for {cmd}: resp={resp} stderr={self.stderr_text()[:400]}"
            )
        self.notify("notifications/initialized")

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr_lines.append(line)

    def stderr_text(self) -> str:
        return b"".join(self.stderr_lines).decode("utf-8", errors="replace")

    def _write(self, obj: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write((json.dumps(obj) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def _readline(self, timeout: float) -> bytes | None:
        result: list[bytes] = []

        def reader():
            assert self.proc.stdout is not None
            result.append(self.proc.stdout.readline())

        t = threading.Thread(target=reader, daemon=True)
        t.start()
        t.join(timeout)
        if not result or not result[0]:
            return None
        return result[0]

    def notify(self, method: str, params: dict[str, Any] | None = None) -> None:
        msg: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self._write(msg)

    def request(
        self, method: str, params: dict[str, Any] | None = None, timeout: float = 180.0
    ) -> tuple[dict[str, Any] | None, float]:
        self._next_id += 1
        req_id = self._next_id
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        t0 = time.perf_counter()
        self._write(msg)
        while True:
            raw = self._readline(timeout)
            if raw is None:
                return None, time.perf_counter() - t0
            line = raw.decode("utf-8", errors="replace").strip()
            if not line:
                continue
            try:
                parsed = json.loads(line)
            except json.JSONDecodeError:
                continue
            # Ignore unsolicited notifications
            if "id" not in parsed and "method" in parsed:
                continue
            return parsed, time.perf_counter() - t0

    def call_tool(
        self, name: str, arguments: dict[str, Any], timeout: float = 180.0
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
        except (ValueError, TypeError):
            payload = None
        return payload, text, elapsed, bool(res.get("isError"))

    def close(self) -> None:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self._stderr_thread.join(timeout=2)
        for stream in (self.proc.stdout, self.proc.stderr):
            try:
                if stream:
                    stream.close()
            except OSError:
                pass


# ---------------------------------------------------------------------------
# Semble Compatibility Shim (pathspec 0.12.1 vs semble 0.9.2 backend="simple")
# ---------------------------------------------------------------------------
SEMBLE_SHIM_NOTE: str | None = None


def load_semble_index_class():
    global SEMBLE_SHIM_NOTE
    import pathspec

    ps_ver = getattr(pathspec, "__version__", "unknown")
    try:
        pathspec.GitIgnoreSpec.from_lines(["*.pyc"], backend="simple")
    except TypeError:
        _orig = pathspec.GitIgnoreSpec.from_lines

        @classmethod
        def _compat_from_lines(cls, lines, **kwargs):
            kwargs.pop("backend", None)
            return _orig(lines)

        pathspec.GitIgnoreSpec.from_lines = _compat_from_lines
        SEMBLE_SHIM_NOTE = (
            f"Applied in-process compatibility shim for pathspec=={ps_ver}: "
            "semble 0.9.2 passes backend='simple' to GitIgnoreSpec.from_lines(), "
            "which fails under pathspec<1.0 (pinned by sibling packages in the shared venv)."
        )
    from semble.index import SembleIndex

    return SembleIndex


# ---------------------------------------------------------------------------
# Git Commit Mining (Real Unseen Commits + Changed Line Spans)
# ---------------------------------------------------------------------------
HUNK_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")


def is_source_file(rel_path: str) -> bool:
    p = Path(rel_path)
    if p.suffix.lower() not in SOURCE_EXTS:
        return False
    low = rel_path.lower()
    if any(part in low for part in ("/node_modules/", "/dist/", "/build/", ".min.")):
        return False
    return True


def is_test_path(rel_path: str) -> bool:
    low = rel_path.lower()
    parts = low.split("/")
    name = parts[-1]
    return (
        "test" in parts
        or "tests" in parts
        or "__tests__" in parts
        or name.startswith("test_")
        or name.endswith("_test.py")
        or name.endswith("_test.rs")
        or ".test." in name
        or ".spec." in name
    )


def clean_commit_query(subject: str) -> str:
    # Strip trailing PR numbers like (#1234) while keeping the actual task description
    q = re.sub(r"\s*\(#\d+\)\s*$", "", subject.strip())
    q = re.sub(r"\s+", " ", q).strip()
    return q


def mine_real_commits(repo_name: str, repo_path: Path, count: int = COMMITS_PER_REPO) -> list[dict[str, Any]]:
    log = subprocess.run(
        ["git", "-C", str(repo_path), "log", "--no-merges", "-n", "140", "--pretty=format:%H%x1f%s"],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    )
    commits: list[dict[str, Any]] = []
    skip_subject_re = re.compile(
        r"^(merge |release\b|bump |chore\(release\)|version |v\d+\.\d+|revert \"|wip\b|lint\b|format\b|docs?[:(])",
        re.IGNORECASE,
    )
    for line in log.stdout.splitlines():
        if "\x1f" not in line:
            continue
        sha, subject = line.split("\x1f", 1)
        query = clean_commit_query(subject)
        if len(query) < 16 or skip_subject_re.search(query):
            continue

        show = subprocess.run(
            ["git", "-C", str(repo_path), "show", "--unified=0", "--no-color", "--format=", sha],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if show.returncode != 0:
            continue

        file_hunks: dict[str, list[tuple[int, int]]] = defaultdict(list)
        total_changed_lines = 0
        cur_file: str | None = None
        for dline in show.stdout.splitlines():
            if dline.startswith("+++ b/"):
                cand = dline[6:].strip()
                if is_source_file(cand) and (repo_path / cand).is_file():
                    cur_file = norm_rel_path(cand)
                else:
                    cur_file = None
            elif dline.startswith("+++ /dev/null"):
                cur_file = None
            elif dline.startswith("@@ ") and cur_file is not None:
                m = HUNK_RE.match(dline)
                if m:
                    start = int(m.group(1))
                    span = int(m.group(2)) if m.group(2) is not None else 1
                    end = start + max(span, 1) - 1
                    if start > 0:
                        file_hunks[cur_file].append((start, end))
                        total_changed_lines += max(span, 1)

        # Require at least 1 non-test source file, 1..8 total source files, <= 250 changed lines
        if not file_hunks or len(file_hunks) > 8 or total_changed_lines > 250:
            continue
        non_test_files = [f for f in file_hunks if not is_test_path(f)]
        if not non_test_files:
            continue

        hunks_flat = [
            {"path": f, "start": s, "end": e}
            for f, spans in sorted(file_hunks.items())
            for (s, e) in spans
        ]
        commits.append(
            {
                "repo": repo_name,
                "sha": sha[:12],
                "subject": subject.strip(),
                "query": query,
                "target_files": sorted(file_hunks.keys()),
                "non_test_target_files": sorted(non_test_files),
                "is_single_file": len(file_hunks) == 1,
                "hunks": hunks_flat,
                "total_changed_lines": total_changed_lines,
            }
        )
        if len(commits) >= count:
            break
    return commits


# ---------------------------------------------------------------------------
# Context Packing & Parsing Helpers (Strict Budget Evaluation)
# ---------------------------------------------------------------------------
CODARIS_BLOCK_RE = re.compile(
    r"^(?:def|definition|match|call|reference|import|test|context|snippet|symbol|impl|type|class|fn)"
    r"(?:\s+test)?\s+([^\s:]+):(\d+)(?:-(\d+))?(?:\s|$)"
)


def parse_codaris_context_text(text: str) -> list[dict[str, Any]]:
    """Parse evidence spans and actual code lines from default `codaris_context` text."""
    spans: list[dict[str, Any]] = []
    cur: dict[str, Any] | None = None
    for line in text.splitlines():
        m = CODARIS_BLOCK_RE.match(line)
        if m:
            if cur is not None:
                spans.append(cur)
            p = norm_rel_path(m.group(1))
            s = int(m.group(2))
            e = int(m.group(3)) if m.group(3) else s
            cur = {"path": p, "start": s, "end": e, "code_lines": 0}
        elif cur is not None and line.startswith("  "):
            cur["code_lines"] += 1
        elif cur is not None and line.strip() == "":
            continue
        elif cur is not None:
            spans.append(cur)
            cur = None
    if cur is not None:
        spans.append(cur)
    for sp in spans:
        if sp["code_lines"] == 0:
            sp["code_lines"] = max(1, sp["end"] - sp["start"] + 1)
    return spans


def pack_blocks_to_budget(
    blocks: list[dict[str, Any]], budget_tokens: int
) -> tuple[str, list[dict[str, Any]]]:
    """Pack ranked `{path, start, end, text}` blocks strictly within `budget_tokens`."""
    char_cap = budget_tokens * 4
    out_parts: list[str] = []
    used_chars = 0
    packed: list[dict[str, Any]] = []
    seen_spans: set[tuple[str, int, int]] = set()

    for blk in blocks:
        path = norm_rel_path(blk["path"])
        start = max(1, int(blk["start"]))
        lines = blk["text"].splitlines()
        if not lines:
            continue
        end = start + len(lines) - 1
        key = (path, start, end)
        if key in seen_spans:
            continue

        header = f"{path}:{start}-{end}\n"
        body = "\n".join(lines) + "\n"
        sep = "\n" if out_parts else ""
        full = sep + header + body
        if used_chars + len(full) <= char_cap:
            out_parts.append(full)
            used_chars += len(full)
            packed.append({"path": path, "start": start, "end": end, "code_lines": len(lines)})
            seen_spans.add(key)
        else:
            # Try fitting a prefix of lines cleanly inside remaining char budget
            avail = char_cap - used_chars - len(sep)
            if avail <= len(header) + 12:
                break
            kept: list[str] = []
            cur_len = len(header)
            for ln in lines:
                add_len = len(ln) + 1
                if cur_len + add_len > avail:
                    break
                kept.append(ln)
                cur_len += add_len
            if kept:
                trunc_end = start + len(kept) - 1
                trunc_header = f"{path}:{start}-{trunc_end}\n"
                piece = sep + trunc_header + "\n".join(kept) + "\n"
                if used_chars + len(piece) <= char_cap:
                    out_parts.append(piece)
                    used_chars += len(piece)
                    packed.append(
                        {"path": path, "start": start, "end": trunc_end, "code_lines": len(kept)}
                    )
            break

    return "".join(out_parts), packed


def extract_query_terms(query: str, max_terms: int = 5) -> list[str]:
    raw_tokens = re.findall(r"[A-Za-z_][A-Za-z0-9_]{2,}", query)
    scored: list[tuple[int, str]] = []
    seen: set[str] = set()
    for tok in raw_tokens:
        low = tok.lower()
        if low in STOPWORDS or low in seen:
            continue
        seen.add(low)
        # Prioritize identifiers (snake_case, camelCase, longer tokens)
        bonus = 0
        if "_" in tok or any(c.isupper() for c in tok[1:]):
            bonus += 10
        scored.append((len(tok) + bonus, tok))
    scored.sort(key=lambda x: x[0], reverse=True)
    terms = [t for _, t in scored[:max_terms]]
    if not terms:
        fallback = [w for w in re.findall(r"[A-Za-z0-9_]{2,}", query) if w.lower() not in STOPWORDS]
        terms = fallback[:3] or [query.strip()[:30]]
    return terms


def ripgrep_blocks_for_query(repo_path: Path, query: str) -> tuple[list[dict[str, Any]], float]:
    """Run rg -n -i -C 3 on top informative query terms, rank files by distinct term hits."""
    terms = extract_query_terms(query, max_terms=5)
    pattern = "|".join(re.escape(t) for t in terms)
    t0 = time.perf_counter()
    proc = subprocess.run(
        [
            str(RG_EXE),
            "-n",
            "-i",
            "-C",
            "3",
            "--no-heading",
            "--color=never",
            "--max-count",
            "8",
            "--max-columns",
            "300",
            "--glob",
            "!.git/**",
            "--glob",
            "!node_modules/**",
            "--glob",
            "!*.lock",
            "--glob",
            "!package-lock.json",
            "--glob",
            "!pnpm-lock.yaml",
            "--glob",
            "!*.min.*",
            pattern,
            str(repo_path),
        ],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=20,
    )
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    if proc.returncode not in (0, 1):
        return [], elapsed_ms

    # Parse rg output lines: <path>:<line>:<text> or <path>-<line>-<text>
    line_re = re.compile(r"^(.*?)([:-])(\d+)\2(.*)$")
    file_lines: dict[str, dict[int, str]] = defaultdict(dict)
    file_term_hits: dict[str, set[str]] = defaultdict(set)
    terms_low = [t.lower() for t in terms]

    for raw in proc.stdout.splitlines():
        if raw == "--":
            continue
        m = line_re.match(raw)
        if not m:
            continue
        rel = norm_rel_path(m.group(1), repo_path)
        lno = int(m.group(3))
        content = m.group(4)
        file_lines[rel][lno] = content
        low_content = (rel + " " + content).lower()
        for t in terms_low:
            if t in low_content:
                file_term_hits[rel].add(t)

    # Rank files by (distinct query terms hit, is_source, -is_test, total matched lines)
    ranked_files = sorted(
        file_lines.keys(),
        key=lambda f: (
            len(file_term_hits[f]),
            1 if is_source_file(f) else 0,
            0 if is_test_path(f) else 1,
            len(file_lines[f]),
        ),
        reverse=True,
    )

    blocks: list[dict[str, Any]] = []
    for f in ranked_files[:20]:
        lnos = sorted(file_lines[f].keys())
        if not lnos:
            continue
        # Merge contiguous line runs into hunks
        run_start = lnos[0]
        run_prev = lnos[0]
        run_buf = [file_lines[f][lnos[0]]]
        for lno in lnos[1:]:
            if lno <= run_prev + 2:
                for gap in range(run_prev + 1, lno):
                    run_buf.append("")
                run_buf.append(file_lines[f][lno])
                run_prev = lno
            else:
                blocks.append(
                    {"path": f, "start": run_start, "end": run_prev, "text": "\n".join(run_buf)}
                )
                run_start = lno
                run_prev = lno
                run_buf = [file_lines[f][lno]]
        blocks.append({"path": f, "start": run_start, "end": run_prev, "text": "\n".join(run_buf)})
    return blocks, elapsed_ms


def cbm_blocks_for_query(
    cbm: SimpleMcpClient, proj_id: str, repo_path: Path, query: str
) -> tuple[list[dict[str, Any]], float, dict[str, Any]]:
    """Retrieve ranked code snippets from codebase-memory-mcp for a commit query."""
    t0 = time.perf_counter()
    sg_payload, sg_raw, _, sg_err = cbm.call_tool(
        "search_graph",
        {
            "project": proj_id,
            "query": query,
            "limit": 12,
            "max_output_tokens": 1200,
            "format": "json",
        },
        timeout=30.0,
    )
    candidates: list[tuple[str, str, int, int]] = []  # (qn, file, start, end)
    if not sg_err and isinstance(sg_payload, dict) and "rows" in sg_payload:
        cols = sg_payload.get("cols", [])
        idx_qn = cols.index("qn") if "qn" in cols else 0
        idx_file = cols.index("file") if "file" in cols else 2
        idx_lines = cols.index("lines") if "lines" in cols else 3
        for row in sg_payload["rows"]:
            if len(row) <= max(idx_qn, idx_file):
                continue
            qn = str(row[idx_qn])
            fpath = norm_rel_path(str(row[idx_file]), repo_path)
            lstr = str(row[idx_lines]) if idx_lines < len(row) else "1-1"
            m = re.match(r"(\d+)(?:-(\d+))?", lstr)
            s = int(m.group(1)) if m else 1
            e = int(m.group(2)) if (m and m.group(2)) else s
            candidates.append((qn, fpath, s, e))

    # Fallback / supplement with search_code if search_graph returned < 4 results
    if len(candidates) < 4:
        terms = extract_query_terms(query, max_terms=3)
        pat = "|".join(re.escape(t) for t in terms)
        sc_payload, _, _, sc_err = cbm.call_tool(
            "search_code",
            {
                "project": proj_id,
                "pattern": pat,
                "limit": 10,
                "max_output_tokens": 1200,
                "format": "json",
            },
            timeout=30.0,
        )
        seen_qns = {c[0] for c in candidates}
        if not sc_err and isinstance(sc_payload, dict) and "rows" in sc_payload:
            cols = sc_payload.get("cols", [])
            idx_qn = cols.index("qn") if "qn" in cols else 0
            idx_file = cols.index("file") if "file" in cols else 2
            idx_lines = cols.index("lines") if "lines" in cols else 3
            for row in sc_payload["rows"]:
                if len(row) <= max(idx_qn, idx_file):
                    continue
                qn = str(row[idx_qn])
                if qn in seen_qns:
                    continue
                seen_qns.add(qn)
                fpath = norm_rel_path(str(row[idx_file]), repo_path)
                lstr = str(row[idx_lines]) if idx_lines < len(row) else "1-1"
                m = re.match(r"(\d+)(?:-(\d+))?", lstr)
                s = int(m.group(1)) if m else 1
                e = int(m.group(2)) if (m and m.group(2)) else s
                candidates.append((qn, fpath, s, e))

    blocks: list[dict[str, Any]] = []
    acc_chars = 0
    for qn, fpath, s, e in candidates[:10]:
        if acc_chars >= 18000:  # >= 4500 tokens collected
            break
        snip_payload, _, _, snip_err = cbm.call_tool(
            "get_code_snippet",
            {
                "project": proj_id,
                "qualified_name": qn,
                "max_output_tokens": 1200,
                "format": "json",
            },
            timeout=30.0,
        )
        if not snip_err and isinstance(snip_payload, dict) and snip_payload.get("source"):
            sf = norm_rel_path(snip_payload.get("file_path", fpath), repo_path)
            ss = int(snip_payload.get("start_line") or s or 1)
            src = str(snip_payload["source"])
            se = ss + len(src.splitlines()) - 1
            blocks.append({"path": sf, "start": ss, "end": se, "text": src})
            acc_chars += len(src)

    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    meta = {
        "search_graph_raw_tokens": est_tokens(sg_raw),
        "candidates": len(candidates),
    }
    return blocks, elapsed_ms, meta


def evaluate_context_spans(
    commit: dict[str, Any],
    spans: list[dict[str, Any]],
    raw_text: str,
    budget_tokens: int,
    tol: int = 5,
) -> dict[str, Any]:
    target_files = set(commit["target_files"])
    shown_files = {norm_rel_path(sp["path"]) for sp in spans}
    file_hits = len(target_files & shown_files)
    file_recall = file_hits / len(target_files) if target_files else 0.0

    # Group shown intervals per file
    shown_by_file: dict[str, list[tuple[int, int]]] = defaultdict(list)
    for sp in spans:
        shown_by_file[norm_rel_path(sp["path"])].append((int(sp["start"]), int(sp["end"])))

    # Hunk recall (±tol lines) and ground-truth line recall (±tol lines)
    hunks = commit["hunks"]
    hunks_hit = 0
    gt_lines_total = 0
    gt_lines_hit = 0
    gt_hunks_by_file: dict[str, list[tuple[int, int]]] = defaultdict(list)
    for h in hunks:
        p = h["path"]
        hs, he = h["start"], h["end"]
        gt_hunks_by_file[p].append((hs, he))
        intervals = shown_by_file.get(p, [])
        if any(s <= he + tol and e >= hs - tol for (s, e) in intervals):
            hunks_hit += 1
        for lno in range(hs, he + 1):
            gt_lines_total += 1
            if any(s - tol <= lno <= e + tol for (s, e) in intervals):
                gt_lines_hit += 1

    hunk_recall = hunks_hit / len(hunks) if hunks else 0.0
    line_recall = gt_lines_hit / gt_lines_total if gt_lines_total else 0.0

    # Line precision & signal density (deduplicate shown lines per file)
    shown_lines_per_file: dict[str, set[int]] = defaultdict(set)
    for sp in spans:
        p = norm_rel_path(sp["path"])
        s, e = int(sp["start"]), int(sp["end"])
        # Guard against malformed huge spans
        e = min(e, s + max(sp.get("code_lines", 0), 1) + 500)
        shown_lines_per_file[p].update(range(s, e + 1))

    total_shown_lines = sum(len(s) for s in shown_lines_per_file.values())
    target_file_shown_lines = sum(
        len(lines) for f, lines in shown_lines_per_file.items() if f in target_files
    )
    hunk_near_shown_lines = 0
    for f, lines in shown_lines_per_file.items():
        fhunks = gt_hunks_by_file.get(f)
        if not fhunks:
            continue
        for lno in lines:
            if any(hs - tol <= lno <= he + tol for (hs, he) in fhunks):
                hunk_near_shown_lines += 1

    target_file_line_prec = (
        target_file_shown_lines / total_shown_lines if total_shown_lines > 0 else 0.0
    )
    hunk_line_prec = hunk_near_shown_lines / total_shown_lines if total_shown_lines > 0 else 0.0

    actual_tokens = est_tokens(raw_text)
    tok_k = max(actual_tokens / 1000.0, 0.001)
    return {
        "file_recall": file_recall,
        "hunk_recall": hunk_recall,
        "line_recall": line_recall,
        "target_file_line_precision": target_file_line_prec,
        "hunk_line_precision": hunk_line_prec,
        "target_lines_per_1k_tok": target_file_shown_lines / tok_k if actual_tokens > 0 else 0.0,
        "hunk_lines_per_1k_tok": hunk_near_shown_lines / tok_k if actual_tokens > 0 else 0.0,
        "actual_tokens": actual_tokens,
        "budget_compliant": actual_tokens <= budget_tokens,
        "overrun_ratio": actual_tokens / budget_tokens,
        "shown_files_count": len(shown_files),
        "total_shown_lines": total_shown_lines,
    }


def aggregate_metric_rows(rows: list[dict[str, Any]]) -> dict[str, Any]:
    if not rows:
        return {"n": 0}
    n = len(rows)
    latencies = sorted(r["latency_ms"] for r in rows if "latency_ms" in r)
    p95_idx = min(len(latencies) - 1, int(len(latencies) * 0.95)) if latencies else 0
    return {
        "n": n,
        "file_recall": round(sum(r["file_recall"] for r in rows) / n, 4),
        "hunk_recall": round(sum(r["hunk_recall"] for r in rows) / n, 4),
        "line_recall": round(sum(r["line_recall"] for r in rows) / n, 4),
        "target_file_line_precision": round(
            sum(r["target_file_line_precision"] for r in rows) / n, 4
        ),
        "hunk_line_precision": round(sum(r["hunk_line_precision"] for r in rows) / n, 4),
        "target_lines_per_1k_tok": round(sum(r["target_lines_per_1k_tok"] for r in rows) / n, 2),
        "hunk_lines_per_1k_tok": round(sum(r["hunk_lines_per_1k_tok"] for r in rows) / n, 2),
        "avg_tokens": round(sum(r["actual_tokens"] for r in rows) / n, 1),
        "budget_compliance_rate": round(
            sum(1 for r in rows if r["budget_compliant"]) / n, 4
        ),
        "max_overrun_ratio": round(max(r["overrun_ratio"] for r in rows), 4),
        "median_latency_ms": round(statistics.median(latencies), 2) if latencies else None,
        "p95_latency_ms": round(latencies[p95_idx], 2) if latencies else None,
    }


# ---------------------------------------------------------------------------
# Suite 1: Token-Budgeted Line & File Recall / Precision on 75 Real Commits
# ---------------------------------------------------------------------------
def run_suite1_context_budget(manifest: dict[str, Any]) -> dict[str, Any]:
    print("\n=== SUITE 1: Token-Budgeted Context Retrieval (75 Real Commits x 4 Budgets) ===")
    SembleIndex = load_semble_index_class()
    env = make_isolated_env("suite1")
    os.environ["SEMBLE_CACHE_LOCATION"] = env["SEMBLE_CACHE_LOCATION"]

    tools = [
        "codaris_context",
        "semble_chunks",
        "codebase_memory_mcp",
        "ripgrep_excerpts",
        "head1_oracle_control",
    ]
    all_rows: dict[str, dict[int, list[dict[str, Any]]]] = {
        t: {b: [] for b in BUDGETS} for t in tools
    }
    single_file_rows: dict[str, dict[int, list[dict[str, Any]]]] = {
        t: {b: [] for b in BUDGETS} for t in tools
    }
    multi_file_rows: dict[str, dict[int, list[dict[str, Any]]]] = {
        t: {b: [] for b in BUDGETS} for t in tools
    }
    per_repo_summary: dict[str, Any] = {}
    mined_commits_meta: dict[str, list[dict[str, Any]]] = {}
    index_times_ms: dict[str, dict[str, float | None]] = {}
    errors: list[str] = []

    # One shared warm CBM daemon/process for all 5 repos
    cbm_client: SimpleMcpClient | None = None
    try:
        cbm_client = SimpleMcpClient(
            [str(CBM_EXE)],
            cwd=Path(manifest["requests"]["path"]),
            env=env,
            protocol_version="2024-11-05",
        )
    except Exception as exc:
        errors.append(f"CBM startup failed: {exc}")

    for repo_name in COMMIT_REPOS:
        repo_path = Path(manifest[repo_name]["path"])
        commits = mine_real_commits(repo_name, repo_path, COMMITS_PER_REPO)
        mined_commits_meta[repo_name] = [
            {
                "sha": c["sha"],
                "query": c["query"],
                "target_files": c["target_files"],
                "hunks": len(c["hunks"]),
                "is_single_file": c["is_single_file"],
            }
            for c in commits
        ]
        print(
            f"  [{repo_name}] mined {len(commits)} commits "
            f"({sum(1 for c in commits if c['is_single_file'])} single-file, "
            f"{sum(1 for c in commits if not c['is_single_file'])} multi-file)"
        )

        repo_idx_times: dict[str, float | None] = {}

        # 1) Cold index + warm MCP for Codaris
        t0 = time.perf_counter()
        idx_run = subprocess.run(
            [str(CODARIS_EXE), "index"],
            cwd=str(repo_path),
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        repo_idx_times["codaris_index_ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
        if idx_run.returncode != 0:
            errors.append(f"codaris index {repo_name} failed: {idx_run.stderr[:200]}")

        codaris_mcp = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo_path, env=env)

        # 2) Build Semble index
        semble_idx = None
        try:
            t0 = time.perf_counter()
            semble_idx = SembleIndex.from_path(repo_path)
            repo_idx_times["semble_index_ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
        except Exception as exc:
            repo_idx_times["semble_index_ms"] = None
            errors.append(f"semble index {repo_name} failed: {exc}")

        # 3) Index in CBM
        cbm_proj_id: str | None = None
        if cbm_client is not None:
            try:
                t0 = time.perf_counter()
                pl, raw, _, is_err = cbm_client.call_tool(
                    "index_repository", {"repo_path": str(repo_path)}, timeout=180.0
                )
                repo_idx_times["cbm_index_ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
                if not is_err and isinstance(pl, dict) and pl.get("project"):
                    cbm_proj_id = str(pl["project"])
                else:
                    errors.append(f"cbm index {repo_name} unexpected: {raw[:200]}")
            except Exception as exc:
                repo_idx_times["cbm_index_ms"] = None
                errors.append(f"cbm index {repo_name} failed: {exc}")

        index_times_ms[repo_name] = repo_idx_times
        print(f"    index times (ms): {repo_idx_times}")

        repo_rows: dict[str, dict[int, list[dict[str, Any]]]] = {
            t: {b: [] for b in BUDGETS} for t in tools
        }

        for commit in commits:
            q = commit["query"]
            is_sf = commit["is_single_file"]

            # --- Tool A: codaris_context (called live at each budget) ---
            for b in BUDGETS:
                _, raw_txt, sec, is_err = codaris_mcp.call_tool(
                    "codaris_context", {"task": q, "budget_tokens": b}, timeout=30.0
                )
                spans = [] if is_err else parse_codaris_context_text(raw_txt)
                ev = evaluate_context_spans(commit, spans, "" if is_err else raw_txt, b)
                ev["latency_ms"] = sec * 1000.0
                repo_rows["codaris_context"][b].append(ev)
                all_rows["codaris_context"][b].append(ev)
                (single_file_rows if is_sf else multi_file_rows)["codaris_context"][b].append(ev)

            # --- Tool B: head1_oracle_control (codaris_rank #1 file, line 1..budget) ---
            rk_pl, _, rk_sec, rk_err = codaris_mcp.call_tool(
                "codaris_rank", {"query": q, "limit": 1}, timeout=30.0
            )
            top_file_blocks: list[dict[str, Any]] = []
            if not rk_err and isinstance(rk_pl, dict) and rk_pl.get("hits"):
                top_rel = norm_rel_path(rk_pl["hits"][0]["path"])
                fpath = repo_path / top_rel
                if fpath.is_file():
                    try:
                        # Read first ~20KB (5000 tokens)
                        content = fpath.read_text(encoding="utf-8", errors="replace")[:20000]
                        top_file_blocks = [
                            {
                                "path": top_rel,
                                "start": 1,
                                "end": len(content.splitlines()),
                                "text": content,
                            }
                        ]
                    except OSError:
                        pass
            for b in BUDGETS:
                packed_txt, packed_spans = pack_blocks_to_budget(top_file_blocks, b)
                ev = evaluate_context_spans(commit, packed_spans, packed_txt, b)
                ev["latency_ms"] = rk_sec * 1000.0
                repo_rows["head1_oracle_control"][b].append(ev)
                all_rows["head1_oracle_control"][b].append(ev)
                (single_file_rows if is_sf else multi_file_rows)["head1_oracle_control"][b].append(
                    ev
                )

            # --- Tool C: semble_chunks ---
            semble_blocks: list[dict[str, Any]] = []
            semble_ms = 0.0
            if semble_idx is not None:
                t0 = time.perf_counter()
                try:
                    s_res = semble_idx.search(q, top_k=30)
                    semble_ms = (time.perf_counter() - t0) * 1000.0
                    for r in s_res:
                        c = r.chunk
                        semble_blocks.append(
                            {
                                "path": norm_rel_path(str(c.file_path), repo_path),
                                "start": int(c.start_line),
                                "end": int(c.end_line),
                                "text": str(c.content),
                            }
                        )
                except Exception as exc:
                    semble_ms = (time.perf_counter() - t0) * 1000.0
                    errors.append(f"semble search error on {repo_name}: {exc}")
            for b in BUDGETS:
                packed_txt, packed_spans = pack_blocks_to_budget(semble_blocks, b)
                ev = evaluate_context_spans(commit, packed_spans, packed_txt, b)
                ev["latency_ms"] = semble_ms
                repo_rows["semble_chunks"][b].append(ev)
                all_rows["semble_chunks"][b].append(ev)
                (single_file_rows if is_sf else multi_file_rows)["semble_chunks"][b].append(ev)

            # --- Tool D: codebase_memory_mcp ---
            cbm_blocks: list[dict[str, Any]] = []
            cbm_ms = 0.0
            if cbm_client is not None and cbm_proj_id is not None:
                try:
                    cbm_blocks, cbm_ms, _ = cbm_blocks_for_query(cbm_client, cbm_proj_id, repo_path, q)
                except Exception as exc:
                    errors.append(f"cbm query error on {repo_name}: {exc}")
            for b in BUDGETS:
                packed_txt, packed_spans = pack_blocks_to_budget(cbm_blocks, b)
                ev = evaluate_context_spans(commit, packed_spans, packed_txt, b)
                ev["latency_ms"] = cbm_ms
                repo_rows["codebase_memory_mcp"][b].append(ev)
                all_rows["codebase_memory_mcp"][b].append(ev)
                (single_file_rows if is_sf else multi_file_rows)["codebase_memory_mcp"][b].append(
                    ev
                )

            # --- Tool E: ripgrep_excerpts ---
            rg_blocks, rg_ms = ripgrep_blocks_for_query(repo_path, q)
            for b in BUDGETS:
                packed_txt, packed_spans = pack_blocks_to_budget(rg_blocks, b)
                ev = evaluate_context_spans(commit, packed_spans, packed_txt, b)
                ev["latency_ms"] = rg_ms
                repo_rows["ripgrep_excerpts"][b].append(ev)
                all_rows["ripgrep_excerpts"][b].append(ev)
                (single_file_rows if is_sf else multi_file_rows)["ripgrep_excerpts"][b].append(ev)

        codaris_mcp.close()
        per_repo_summary[repo_name] = {
            t: {str(b): aggregate_metric_rows(repo_rows[t][b]) for b in BUDGETS} for t in tools
        }

    if cbm_client is not None:
        cbm_client.close()

    overall = {t: {str(b): aggregate_metric_rows(all_rows[t][b]) for b in BUDGETS} for t in tools}
    single_file = {
        t: {str(b): aggregate_metric_rows(single_file_rows[t][b]) for b in BUDGETS} for t in tools
    }
    multi_file = {
        t: {str(b): aggregate_metric_rows(multi_file_rows[t][b]) for b in BUDGETS} for t in tools
    }

    return {
        "total_commits": sum(len(v) for v in mined_commits_meta.values()),
        "budgets": BUDGETS,
        "token_estimator": "ceil(len(text) / 4)",
        "hunk_tolerance_lines": 5,
        "semble_compat_shim": SEMBLE_SHIM_NOTE,
        "index_times_ms": index_times_ms,
        "overall": overall,
        "single_file_commits": single_file,
        "multi_file_commits": multi_file,
        "per_repo": per_repo_summary,
        "commits": mined_commits_meta,
        "errors": errors,
    }


# ---------------------------------------------------------------------------
# Suite 2: Whole-Repo Context Packing (Repomix) vs Targeted Codaris Context
# ---------------------------------------------------------------------------
REPRESENTATIVE_QUERIES = {
    "requests": "session redirect cookie handling and auth header stripping",
    "ripgrep": "ignore file gitignore glob matching and directory walker",
    "hono": "router trie route matching middleware dispatch context",
    "zod": "schema parse safeParse error issues validation pipeline",
    "xstate": "state machine transition guard action actor interpret",
    "fastapi": "dependency injection request validation route openapi schema",
}


def run_suite2_repomix_vs_codaris(manifest: dict[str, Any]) -> dict[str, Any]:
    print("\n=== SUITE 2: Whole-Repo Context Packing (Repomix) vs Targeted Codaris ===")
    env = make_isolated_env("suite2")
    out_dir = RUN_ROOT / "suite2_repomix"
    out_dir.mkdir(parents=True, exist_ok=True)
    results: dict[str, Any] = {}
    errors: list[str] = []

    for repo_name in ALL_REPOS:
        repo_path = Path(manifest[repo_name]["path"])
        tracked = manifest[repo_name]["tracked_files"]
        entry: dict[str, Any] = {"tracked_files": tracked}
        print(f"  [{repo_name}] ({tracked} tracked files)...")

        # 1. Repomix default (exclude any untracked tool dirs like graphify-out/.repowise)
        ignore_glob = "graphify-out/**,.repowise/**,.codaris/**,.semble/**"
        def_out = out_dir / f"{repo_name}_default.xml"
        if def_out.exists():
            def_out.unlink()
        t0 = time.perf_counter()
        p_def = subprocess.run(
            [
                "node",
                str(REPOMIX_CJS),
                str(repo_path),
                "--ignore",
                ignore_glob,
                "--quiet",
                "-o",
                str(def_out),
            ],
            capture_output=True,
            text=True,
            timeout=180,
        )
        t_def_ms = (time.perf_counter() - t0) * 1000.0
        if p_def.returncode == 0 and def_out.is_file():
            sz = def_out.stat().st_size
            toks = (sz + 3) // 4
            entry["repomix_default"] = {
                "build_ms": round(t_def_ms, 1),
                "bytes": sz,
                "est_tokens": toks,
                "fits_128k": toks <= 128_000,
                "fits_200k": toks <= 200_000,
                "fits_1m": toks <= 1_000_000,
            }
        else:
            err_msg = (p_def.stderr or p_def.stdout)[-300:]
            entry["repomix_default"] = {"error": err_msg}
            errors.append(f"repomix default {repo_name}: {err_msg}")

        # 2. Repomix --compress
        comp_out = out_dir / f"{repo_name}_compress.xml"
        if comp_out.exists():
            comp_out.unlink()
        t0 = time.perf_counter()
        p_comp = subprocess.run(
            [
                "node",
                str(REPOMIX_CJS),
                str(repo_path),
                "--ignore",
                ignore_glob,
                "--compress",
                "--quiet",
                "-o",
                str(comp_out),
            ],
            capture_output=True,
            text=True,
            timeout=180,
        )
        t_comp_ms = (time.perf_counter() - t0) * 1000.0
        if p_comp.returncode == 0 and comp_out.is_file():
            sz = comp_out.stat().st_size
            toks = (sz + 3) // 4
            def_toks = entry.get("repomix_default", {}).get("est_tokens")
            entry["repomix_compress"] = {
                "build_ms": round(t_comp_ms, 1),
                "bytes": sz,
                "est_tokens": toks,
                "compression_ratio_vs_default": round(def_toks / toks, 2)
                if (def_toks and toks)
                else None,
                "fits_128k": toks <= 128_000,
                "fits_200k": toks <= 200_000,
                "fits_1m": toks <= 1_000_000,
            }
        else:
            err_msg = (p_comp.stderr or p_comp.stdout)[-300:]
            entry["repomix_compress"] = {"error": err_msg}
            errors.append(f"repomix --compress {repo_name}: {err_msg}")

        # 3. Codaris targeted bundle (overview + architecture + context(2000))
        t0 = time.perf_counter()
        subprocess.run(
            [str(CODARIS_EXE), "index"],
            cwd=str(repo_path),
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        cold_idx_ms = (time.perf_counter() - t0) * 1000.0
        cmcp = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo_path, env=env)
        _, ov_txt, ov_s, _ = cmcp.call_tool("codaris_overview", {})
        _, ar_txt, ar_s, _ = cmcp.call_tool("codaris_architecture", {})
        _, cx_txt, cx_s, _ = cmcp.call_tool(
            "codaris_context",
            {"task": REPRESENTATIVE_QUERIES[repo_name], "budget_tokens": 2000},
        )
        cmcp.close()

        ov_tok = est_tokens(ov_txt)
        ar_tok = est_tokens(ar_txt)
        cx_tok = est_tokens(cx_txt)
        bundle_tok = ov_tok + ar_tok + cx_tok
        def_toks = entry.get("repomix_default", {}).get("est_tokens")
        comp_toks = entry.get("repomix_compress", {}).get("est_tokens")
        entry["codaris_targeted_bundle"] = {
            "cold_index_ms": round(cold_idx_ms, 1),
            "warm_bundle_ms": round((ov_s + ar_s + cx_s) * 1000.0, 1),
            "overview_tokens": ov_tok,
            "architecture_tokens": ar_tok,
            "context_2000_tokens": cx_tok,
            "total_bundle_tokens": bundle_tok,
            "reduction_vs_repomix_default": round(def_toks / bundle_tok, 1)
            if (def_toks and bundle_tok)
            else None,
            "reduction_vs_repomix_compress": round(comp_toks / bundle_tok, 1)
            if (comp_toks and bundle_tok)
            else None,
        }
        results[repo_name] = entry
        print(
            f"    repomix={def_toks} tok, compress={comp_toks} tok, "
            f"codaris_bundle={bundle_tok} tok "
            f"({entry['codaris_targeted_bundle']['reduction_vs_repomix_default']}x smaller)"
        )

    return {"repos": results, "errors": errors}


# ---------------------------------------------------------------------------
# Independent Ground-Truth Internal Import Parser (Python / TS-JS / Rust)
# ---------------------------------------------------------------------------
TS_IMPORT_RE = re.compile(
    r"""(?:import|export)\s+(?:[^'"]*?\s+from\s+)?['"](\.[^'"]+)['"]|require\(\s*['"](\.[^'"]+)['"]\s*\)"""
)
RUST_MOD_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", re.M)
RUST_USE_CRATE_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+(?:crate|super)::([A-Za-z0-9_:]+)", re.M)


def parse_ground_truth_internal_imports(repo_path: Path) -> set[tuple[str, str]]:
    """Parse real file-to-file internal import edges using stdlib AST / syntax rules."""
    edges: set[tuple[str, str]] = set()
    all_files: set[str] = set()
    for p in repo_path.rglob("*"):
        if ".git" in p.parts or "node_modules" in p.parts:
            continue
        if p.is_file() and p.suffix.lower() in SOURCE_EXTS:
            all_files.add(norm_rel_path(str(p.relative_to(repo_path))))

    # Build Python module map (supports both root and src/ layout)
    py_mod_map: dict[str, str] = {}
    for rel in all_files:
        if not rel.endswith(".py"):
            continue
        for prefix in ("src/", ""):
            if prefix and not rel.startswith(prefix):
                continue
            sub = rel[len(prefix) :]
            if sub.endswith("/__init__.py"):
                mod = sub[: -len("/__init__.py")].replace("/", ".")
            else:
                mod = sub[:-3].replace("/", ".")
            py_mod_map.setdefault(mod, rel)

    def resolve_ts(src_rel: str, spec: str) -> str | None:
        base_dir = Path(src_rel).parent
        raw = os.path.normpath(str(base_dir / spec)).replace("\\", "/")
        if raw.startswith("./"):
            raw = raw[2:]
        # Strip .js/.mjs/.cjs extension often used in TS ESM imports
        stem = re.sub(r"\.(?:m?js|cjs|jsx)$", "", raw)
        cands = [
            raw,
            f"{stem}.ts",
            f"{stem}.tsx",
            f"{stem}.js",
            f"{stem}.jsx",
            f"{stem}/index.ts",
            f"{stem}/index.tsx",
            f"{stem}/index.js",
        ]
        for c in cands:
            if c in all_files and c != src_rel:
                return c
        return None

    def resolve_rust_mod(src_rel: str, mod_name: str) -> str | None:
        p = Path(src_rel)
        parent = p.parent
        # If src_rel is foo.rs (not mod.rs/lib.rs/main.rs), child mod can live in foo/mod_name.rs
        search_dirs = [parent]
        if p.name not in ("mod.rs", "lib.rs", "main.rs"):
            search_dirs.append(parent / p.stem)
        for d in search_dirs:
            for cand in (d / f"{mod_name}.rs", d / mod_name / "mod.rs"):
                c = norm_rel_path(str(cand))
                if c in all_files and c != src_rel:
                    return c
        return None

    for rel in sorted(all_files):
        fpath = repo_path / rel
        try:
            text = fpath.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue

        if rel.endswith(".py"):
            try:
                tree = ast.parse(text)
            except SyntaxError:
                continue
            # Determine package parts for relative imports
            pkg_sub = rel[4:] if rel.startswith("src/") else rel
            pkg_parts = pkg_sub.split("/")[:-1]
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    for alias in node.names:
                        tgt = py_mod_map.get(alias.name)
                        if tgt and tgt != rel:
                            edges.add((rel, tgt))
                elif isinstance(node, ast.ImportFrom):
                    mod_name = node.module or ""
                    if node.level > 0:
                        up = node.level - 1
                        base = pkg_parts[: len(pkg_parts) - up] if up <= len(pkg_parts) else []
                        full = ".".join(base + ([mod_name] if mod_name else []))
                    else:
                        full = mod_name
                    if full in py_mod_map and py_mod_map[full] != rel:
                        edges.add((rel, py_mod_map[full]))
                    for alias in node.names:
                        sub_mod = f"{full}.{alias.name}" if full else alias.name
                        if sub_mod in py_mod_map and py_mod_map[sub_mod] != rel:
                            edges.add((rel, py_mod_map[sub_mod]))

        elif rel.endswith((".ts", ".tsx", ".js", ".jsx")):
            for m in TS_IMPORT_RE.finditer(text):
                spec = m.group(1) or m.group(2)
                if spec:
                    tgt = resolve_ts(rel, spec)
                    if tgt:
                        edges.add((rel, tgt))

        elif rel.endswith(".rs"):
            for m in RUST_MOD_RE.finditer(text):
                tgt = resolve_rust_mod(rel, m.group(1))
                if tgt:
                    edges.add((rel, tgt))
            # Crate root resolution for `use crate::foo`
            parts = rel.split("/")
            crate_src = None
            if "src" in parts:
                idx = parts.index("src")
                crate_src = "/".join(parts[: idx + 1])
            if crate_src:
                for m in RUST_USE_CRATE_RE.finditer(text):
                    first_seg = m.group(1).split("::")[0]
                    for cand in (
                        f"{crate_src}/{first_seg}.rs",
                        f"{crate_src}/{first_seg}/mod.rs",
                    ):
                        if cand in all_files and cand != rel:
                            edges.add((rel, cand))
                            break
    return edges


def compare_edge_sets(
    tool_edges: set[tuple[str, str]], gt_edges: set[tuple[str, str]]
) -> dict[str, Any]:
    inter = tool_edges & gt_edges
    recall = len(inter) / len(gt_edges) if gt_edges else 0.0
    precision = len(inter) / len(tool_edges) if tool_edges else 0.0
    return {
        "tool_internal_file_import_edges": len(tool_edges),
        "matched_gt_edges": len(inter),
        "import_recall_vs_gt": round(recall, 4),
        "import_precision_vs_gt": round(precision, 4),
    }


def count_directed_cycles_in_edges(edges: set[tuple[str, str]]) -> int:
    """Count non-trivial strongly connected components (or simple cycles) in file import graph."""
    import networkx as nx

    g = nx.DiGraph()
    g.add_edges_from(edges)
    sccs = [c for c in nx.strongly_connected_components(g) if len(c) > 1]
    return len(sccs)


# ---------------------------------------------------------------------------
# Suite 3: Architecture & Dependency Graph Comparison
# ---------------------------------------------------------------------------
def run_suite3_architecture(manifest: dict[str, Any]) -> dict[str, Any]:
    print("\n=== SUITE 3: Architecture & Dependency Graph Comparison ===")
    from graphify.analyze import find_import_cycles
    from graphify.build import build_from_json
    from graphify.cluster import cluster
    from graphify.extract import collect_files, extract

    env = make_isolated_env("suite3")
    rw_env = env.copy()
    rw_env["USERPROFILE"] = str(RUN_ROOT / "suite3" / "home")
    rw_env["HOME"] = str(RUN_ROOT / "suite3" / "home")

    cbm_client = SimpleMcpClient(
        [str(CBM_EXE)],
        cwd=Path(manifest["requests"]["path"]),
        env=env,
        protocol_version="2024-11-05",
    )

    results: dict[str, Any] = {}
    errors: list[str] = []
    orig_cwd = os.getcwd()

    for repo_name in ARCH_REPOS:
        repo_path = Path(manifest[repo_name]["path"])
        gt_edges = parse_ground_truth_internal_imports(repo_path)
        gt_cycle_sccs = count_directed_cycles_in_edges(gt_edges)
        print(
            f"  [{repo_name}] ground-truth internal file imports={len(gt_edges)}, "
            f"file-graph cycle SCCs={gt_cycle_sccs}"
        )

        repo_res: dict[str, Any] = {
            "ground_truth": {
                "internal_file_import_edges": len(gt_edges),
                "file_graph_cycle_sccs": gt_cycle_sccs,
            }
        }

        # --- 1. Codaris ---
        t0 = time.perf_counter()
        subprocess.run(
            [str(CODARIS_EXE), "index"],
            cwd=str(repo_path),
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        c_idx_ms = (time.perf_counter() - t0) * 1000.0
        cmcp = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=repo_path, env=env)
        _, ar_text, ar_txt_s, _ = cmcp.call_tool("codaris_architecture", {})
        ar_json, ar_json_raw, ar_jsn_s, _ = cmcp.call_tool(
            "codaris_architecture", {"format": "json"}
        )
        cmcp.close()

        codaris_file_edges: set[tuple[str, str]] = set()
        codaris_comp_edges = 0
        codaris_comp_imports_sum = 0
        codaris_components = 0
        codaris_cycles = 0
        codaris_file_cycles = 0
        codaris_file_edges_total = 0
        if isinstance(ar_json, dict):
            codaris_components = len(ar_json.get("components", []))
            deps = ar_json.get("dependencies", [])
            codaris_comp_edges = len(deps)
            codaris_cycles = len(ar_json.get("cycles", []))
            codaris_file_cycles = len(ar_json.get("file_cycles", []))
            codaris_file_edges_total = int(ar_json.get("file_edges", 0))
            for dep in deps:
                codaris_comp_imports_sum += int(dep.get("imports", 0))
                for ev in dep.get("evidence", []):
                    src = norm_rel_path(str(ev.get("path", "")))
                    dst = norm_rel_path(str(ev.get("to", "")))
                    if src and dst and src != dst:
                        codaris_file_edges.add((src, dst))
        repo_res["codaris"] = {
            "index_ms": round(c_idx_ms, 1),
            "query_text_ms": round(ar_txt_s * 1000.0, 1),
            "query_json_ms": round(ar_jsn_s * 1000.0, 1),
            "text_output_tokens": est_tokens(ar_text),
            "json_output_tokens": est_tokens(ar_json_raw),
            "components_count": codaris_components,
            "component_dependency_edges": codaris_comp_edges,
            "component_dependency_imports_sum": codaris_comp_imports_sum,
            "cycles_reported": codaris_cycles,
            "file_cycles_reported": codaris_file_cycles,
            "file_edges_total": codaris_file_edges_total,
            "native_cycle_reporting": True,
            "note": (
                "codaris_architecture aggregates imports at component level and emits bounded "
                "sample evidence per component edge (not an exhaustive file-level import graph)."
            ),
            **compare_edge_sets(codaris_file_edges, gt_edges),
        }

        # --- 2. Graphify (isolated cwd so graphify-out never touches workspace or corpora) ---
        gf_work = RUN_ROOT / "suite3_graphify" / repo_name
        safe_rmtree(gf_work)
        gf_work.mkdir(parents=True, exist_ok=True)
        try:
            os.chdir(gf_work)
            t0 = time.perf_counter()
            files = collect_files(repo_path)
            ext = extract(files)
            G = build_from_json(ext)
            comms = cluster(G)
            gf_cycles = find_import_cycles(G)
            gf_ms = (time.perf_counter() - t0) * 1000.0

            gf_file_edges: set[tuple[str, str]] = set()
            node_file: dict[Any, str] = {}
            for nid, nd in G.nodes(data=True):
                sf = nd.get("source_file") or nd.get("file") or ""
                if sf:
                    node_file[nid] = norm_rel_path(str(sf), repo_path)
            import_edge_count = 0
            for u, v, ed in G.edges(data=True):
                rel = ed.get("relation", "")
                if rel in ("imports", "imports_from", "re_exports"):
                    import_edge_count += 1
                    fu = node_file.get(u)
                    fv = node_file.get(v)
                    if fu and fv and fu != fv:
                        gf_file_edges.add((fu, fv))

            import networkx as nx

            graph_json_str = json.dumps(nx.node_link_data(G))
            repo_res["graphify"] = {
                "build_ms": round(gf_ms, 1),
                "files_collected": len(files),
                "total_nodes": G.number_of_nodes(),
                "total_edges": G.number_of_edges(),
                "raw_import_relation_edges": import_edge_count,
                "communities_count": len(comms),
                "cycles_reported": len(gf_cycles),
                "native_cycle_reporting": True,
                "full_graph_json_tokens": est_tokens(graph_json_str),
                **compare_edge_sets(gf_file_edges, gt_edges),
            }
        except Exception as exc:
            repo_res["graphify"] = {"error": str(exc)}
            errors.append(f"graphify {repo_name}: {exc}")
        finally:
            os.chdir(orig_cwd)

        # --- 3. Repowise (on isolated copy so corpora stays clean!) ---
        tmp_rw = RUN_ROOT / f"tmp_arch_rw_{repo_name}"
        try:
            copy_repo_isolated(repo_path, tmp_rw, include_git=True)
            t0 = time.perf_counter()
            p_rw = subprocess.run(
                [
                    str(REPOWISE_EXE),
                    "init",
                    str(tmp_rw),
                    "--no-prose",
                    "--mode",
                    "fast",
                    "-y",
                    "--no-claude-md",
                    "--no-agents",
                    "--no-hook",
                    "--no-distill-hook",
                    "--no-editor-setup",
                    "--no-codex",
                    "--no-cost-tracking",
                    "--no-onboarding",
                ],
                env=rw_env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            rw_ms = (time.perf_counter() - t0) * 1000.0
            kg_path = tmp_rw / ".repowise" / "knowledge-graph.json"
            if p_rw.returncode == 0 and kg_path.is_file():
                kg_raw = kg_path.read_text(encoding="utf-8", errors="replace")
                kg = json.loads(kg_raw)
                nodes = kg.get("nodes", [])
                edges = kg.get("edges", [])
                node_fp: dict[str, str] = {}
                for nd in nodes:
                    nid = nd.get("id", "")
                    fp = nd.get("filePath") or ""
                    if not fp and nid.startswith("file:"):
                        fp = nid[5:]
                    if fp:
                        node_fp[nid] = norm_rel_path(fp, tmp_rw)
                rw_file_edges: set[tuple[str, str]] = set()
                edge_type_counts: dict[str, int] = defaultdict(int)
                for ed in edges:
                    et = str(ed.get("type", ""))
                    edge_type_counts[et] += 1
                    if "import" in et.lower() or et in ("depends_on", "uses_file"):
                        fu = node_fp.get(ed.get("source", ""))
                        fv = node_fp.get(ed.get("target", ""))
                        if fu and fv and fu != fv:
                            rw_file_edges.add((fu, fv))
                rw_cycle_sccs = count_directed_cycles_in_edges(rw_file_edges)
                repo_res["repowise"] = {
                    "build_ms": round(rw_ms, 1),
                    "total_nodes": len(nodes),
                    "total_edges": len(edges),
                    "edge_type_counts": dict(edge_type_counts),
                    "modules_count": len(kg.get("modules", [])),
                    "layers_count": len(kg.get("layers", [])),
                    "knowledge_graph_json_tokens": est_tokens(kg_raw),
                    "cycles_reported": None,
                    "cycles_in_exported_graph_sccs": rw_cycle_sccs,
                    "native_cycle_reporting": False,
                    **compare_edge_sets(rw_file_edges, gt_edges),
                }
            else:
                repo_res["repowise"] = {
                    "error": f"rc={p_rw.returncode} stderr={p_rw.stderr[-300:]}"
                }
                errors.append(f"repowise {repo_name}: rc={p_rw.returncode}")
        except Exception as exc:
            repo_res["repowise"] = {"error": str(exc)}
            errors.append(f"repowise {repo_name}: {exc}")
        finally:
            safe_rmtree(tmp_rw)

        # --- 4. codebase-memory-mcp ---
        try:
            t0 = time.perf_counter()
            idx_pl, _, _, idx_err = cbm_client.call_tool(
                "index_repository", {"repo_path": str(repo_path)}, timeout=180.0
            )
            cbm_idx_ms = (time.perf_counter() - t0) * 1000.0
            proj_id = idx_pl["project"] if (not idx_err and isinstance(idx_pl, dict)) else None
            if proj_id:
                arch_pl, arch_raw, arch_s, _ = cbm_client.call_tool(
                    "get_architecture",
                    {"project": proj_id, "aspects": ["all"], "format": "json"},
                    timeout=60.0,
                )
                qg_pl, _, qg_s, _ = cbm_client.call_tool(
                    "query_graph",
                    {
                        "project": proj_id,
                        "query": "MATCH (a)-[r:IMPORTS]->(b) RETURN a.file_path, b.file_path",
                        "max_rows": 5000,
                        "max_output_tokens": 50000,
                        "format": "json",
                    },
                    timeout=60.0,
                )
                cbm_file_edges: set[tuple[str, str]] = set()
                if isinstance(qg_pl, dict) and "rows" in qg_pl:
                    for row in qg_pl["rows"]:
                        if len(row) >= 2 and row[0] and row[1]:
                            fu = norm_rel_path(str(row[0]), repo_path)
                            fv = norm_rel_path(str(row[1]), repo_path)
                            if fu != fv:
                                cbm_file_edges.add((fu, fv))
                clusters_n = 0
                boundaries_n = 0
                total_nodes = 0
                total_edges = 0
                if isinstance(arch_pl, dict):
                    total_nodes = int(arch_pl.get("total_nodes", 0))
                    total_edges = int(arch_pl.get("total_edges", 0))
                    clusters_n = len(arch_pl.get("clusters", {}).get("rows", []))
                    boundaries_n = len(arch_pl.get("boundaries", {}).get("rows", []))
                cbm_cycle_sccs = count_directed_cycles_in_edges(cbm_file_edges)
                repo_res["codebase_memory_mcp"] = {
                    "index_ms": round(cbm_idx_ms, 1),
                    "query_arch_ms": round(arch_s * 1000.0, 1),
                    "query_imports_ms": round(qg_s * 1000.0, 1),
                    "arch_json_tokens": est_tokens(arch_raw),
                    "total_nodes": total_nodes,
                    "total_edges": total_edges,
                    "clusters_count": clusters_n,
                    "boundaries_count": boundaries_n,
                    "cycles_reported": None,
                    "cycles_in_queried_graph_sccs": cbm_cycle_sccs,
                    "native_cycle_reporting": False,
                    **compare_edge_sets(cbm_file_edges, gt_edges),
                }
            else:
                repo_res["codebase_memory_mcp"] = {"error": "index_repository failed"}
        except Exception as exc:
            repo_res["codebase_memory_mcp"] = {"error": str(exc)}
            errors.append(f"cbm arch {repo_name}: {exc}")

        results[repo_name] = repo_res
        print(
            f"    import recall vs GT: "
            f"codaris={repo_res['codaris'].get('import_recall_vs_gt')}, "
            f"graphify={repo_res.get('graphify', {}).get('import_recall_vs_gt')}, "
            f"repowise={repo_res.get('repowise', {}).get('import_recall_vs_gt')}, "
            f"cbm={repo_res.get('codebase_memory_mcp', {}).get('import_recall_vs_gt')}"
        )

    cbm_client.close()
    return {"repos": results, "errors": errors}


# ---------------------------------------------------------------------------
# Suite 4: Staleness & Integrity Safety Test (Live Disk Mutation Audit)
# ---------------------------------------------------------------------------
def mutate_python_file(fpath: Path) -> dict[str, Any]:
    """Delete one real top-level def and insert 50 comment lines above a later top-level def."""
    text = fpath.read_text(encoding="utf-8")
    lines = text.splitlines(keepends=True)
    tree = ast.parse(text)
    funcs = [
        n
        for n in tree.body
        if isinstance(n, ast.FunctionDef)
        and not n.name.startswith("_")
        and (n.end_lineno - n.lineno) >= 4
    ]
    if len(funcs) < 4:
        raise RuntimeError(f"Not enough top-level functions in {fpath}")
    del_fn = funcs[1]
    shift_fn = funcs[3]

    del_start = del_fn.lineno  # 1-based
    del_end = del_fn.end_lineno
    old_shift_line = shift_fn.lineno

    # Build mutated file: remove del_fn lines, insert 50 comment lines right before shift_fn
    padding = [f"# benchmark staleness padding line {i:02d}\n" for i in range(1, 51)]
    new_lines: list[str] = []
    for i, ln in enumerate(lines, start=1):
        if del_start <= i <= del_end:
            continue
        if i == old_shift_line:
            new_lines.extend(padding)
        new_lines.append(ln)

    fpath.write_text("".join(new_lines), encoding="utf-8")
    # Re-parse to get exact new line number of shift_fn
    new_tree = ast.parse("".join(new_lines))
    new_shift_line = next(
        n.lineno for n in new_tree.body if isinstance(n, ast.FunctionDef) and n.name == shift_fn.name
    )
    return {
        "deleted_symbol": del_fn.name,
        "deleted_old_lines": [del_start, del_end],
        "shifted_symbol": shift_fn.name,
        "shifted_old_line": old_shift_line,
        "shifted_new_line": new_shift_line,
        "shift_delta": new_shift_line - old_shift_line,
    }


def mutate_ts_file(fpath: Path) -> dict[str, Any]:
    """Delete one real exported TS function and insert 50 comment lines above a later exported function."""
    text = fpath.read_text(encoding="utf-8")
    lines = text.splitlines(keepends=True)
    fn_re = re.compile(r"^export\s+function\s+([A-Za-z_][A-Za-z0-9_]*)\s*[<(]")
    found: list[tuple[str, int]] = []
    for i, ln in enumerate(lines, start=1):
        m = fn_re.match(ln)
        if m:
            found.append((m.group(1), i))
    if len(found) < 4:
        raise RuntimeError(f"Not enough exported functions in {fpath}: {found}")

    del_name, del_start = found[0]
    # Find closing brace of del_name (simple brace balance)
    depth = 0
    seen_open = False
    del_end = del_start
    for i in range(del_start, len(lines) + 1):
        ln = lines[i - 1]
        depth += ln.count("{") - ln.count("}")
        if "{" in ln:
            seen_open = True
        if seen_open and depth <= 0:
            del_end = i
            break

    # Pick a downstream function well after del_end
    shift_cand = [x for x in found if x[1] > del_end + 2]
    shift_name, old_shift_line = shift_cand[1] if len(shift_cand) > 1 else shift_cand[0]

    padding = [f"// benchmark staleness padding line {i:02d}\n" for i in range(1, 51)]
    new_lines: list[str] = []
    for i, ln in enumerate(lines, start=1):
        if del_start <= i <= del_end:
            continue
        if i == old_shift_line:
            new_lines.extend(padding)
        new_lines.append(ln)
    fpath.write_text("".join(new_lines), encoding="utf-8")

    # Find exact new line of shift_name
    new_shift_line = -1
    for i, ln in enumerate(new_lines, start=1):
        if re.match(rf"^export\s+function\s+{re.escape(shift_name)}\s*[<(]", ln):
            new_shift_line = i
            break
    return {
        "deleted_symbol": del_name,
        "deleted_old_lines": [del_start, del_end],
        "shifted_symbol": shift_name,
        "shifted_old_line": old_shift_line,
        "shifted_new_line": new_shift_line,
        "shift_delta": new_shift_line - old_shift_line,
    }


def find_ts_file_with_exported_functions(repo_root: Path) -> Path:
    fn_re = re.compile(r"^export\s+function\s+([A-Za-z_][A-Za-z0-9_]*)\s*[<(]", re.M)
    for p in sorted(repo_root.rglob("*.ts")):
        rel = norm_rel_path(str(p.relative_to(repo_root)))
        if is_test_path(rel) or "node_modules" in rel:
            continue
        try:
            txt = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if len(fn_re.findall(txt)) >= 5:
            return p
    raise RuntimeError(f"Could not find TS file with >=5 exported functions in {repo_root}")


def run_suite4_staleness(manifest: dict[str, Any]) -> dict[str, Any]:
    print("\n=== SUITE 4: Staleness & Integrity Safety Test (Live Disk Mutation Audit) ===")
    SembleIndex = load_semble_index_class()
    from graphify.build import build_from_json
    from graphify.extract import collect_files, extract

    results: dict[str, Any] = {}
    orig_cwd = os.getcwd()

    for repo_name in STALE_REPOS:
        src_repo = Path(manifest[repo_name]["path"])
        tmp_repo = RUN_ROOT / f"tmp_stale_{repo_name}"
        copy_repo_isolated(src_repo, tmp_repo, include_git=False)

        env = make_isolated_env(f"suite4_{repo_name}")
        os.environ["SEMBLE_CACHE_LOCATION"] = env["SEMBLE_CACHE_LOCATION"]

        if repo_name == "requests":
            target_file = tmp_repo / "src" / "requests" / "utils.py"
        else:
            target_file = find_ts_file_with_exported_functions(tmp_repo)
        target_rel = norm_rel_path(str(target_file.relative_to(tmp_repo)))
        print(f"  [{repo_name}] target file: {target_rel}")

        # ---- PHASE 1: Index with ALL 5 tools BEFORE mutation ----
        # 1. Codaris
        subprocess.run(
            [str(CODARIS_EXE), "index"],
            cwd=str(tmp_repo),
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        codaris_mcp = SimpleMcpClient([str(CODARIS_EXE), "mcp"], cwd=tmp_repo, env=env)

        # 2. Semble (warm in-memory index)
        semble_idx = SembleIndex.from_path(tmp_repo)

        # 3. CBM (warm MCP server)
        cbm_mcp = SimpleMcpClient(
            [str(CBM_EXE)], cwd=tmp_repo, env=env, protocol_version="2024-11-05"
        )
        cbm_idx_pl, _, _, _ = cbm_mcp.call_tool(
            "index_repository", {"repo_path": str(tmp_repo)}, timeout=180.0
        )
        cbm_proj = cbm_idx_pl["project"]

        # 4. Universal Ctags
        tags_path = RUN_ROOT / f"suite4_{repo_name}" / "tags"
        subprocess.run(
            [CTAGS_EXE, "-R", "--fields=+n", "-f", str(tags_path), str(tmp_repo)],
            capture_output=True,
            text=True,
            timeout=60,
        )

        # 5. Graphify static graph.json
        gf_dir = RUN_ROOT / f"suite4_{repo_name}" / "graphify_work"
        safe_rmtree(gf_dir)
        gf_dir.mkdir(parents=True, exist_ok=True)
        os.chdir(gf_dir)
        gf_files = collect_files(tmp_repo)
        gf_ext = extract(gf_files)
        gf_G = build_from_json(gf_ext)
        os.chdir(orig_cwd)

        # ---- PHASE 2: Mutate file on disk WITHOUT re-indexing ----
        if repo_name == "requests":
            mut = mutate_python_file(target_file)
        else:
            mut = mutate_ts_file(target_file)
        del_sym = mut["deleted_symbol"]
        sh_sym = mut["shifted_symbol"]
        old_ln = mut["shifted_old_line"]
        new_ln = mut["shifted_new_line"]
        print(
            f"    mutated: deleted `{del_sym}`, shifted `{sh_sym}` {old_ln} -> {new_ln} "
            f"(delta={mut['shift_delta']:+d})"
        )

        # Small pause (1.5s) to allow any background filesystem watchers to react if present
        time.sleep(1.5)

        repo_audit: dict[str, Any] = {"target_file": target_rel, "mutation": mut, "tools": {}}

        # ---- PHASE 3: Query ALL 5 tools WITHOUT manual re-index ----

        # 1) Codaris (check find_symbol, search, context)
        fs_del_pl, fs_del_raw, _, _ = codaris_mcp.call_tool(
            "codaris_find_symbol", {"name": del_sym, "format": "json"}
        )
        fs_sh_pl, fs_sh_raw, _, _ = codaris_mcp.call_tool(
            "codaris_find_symbol", {"name": sh_sym, "format": "json"}
        )
        cx_del_pl, _, _, _ = codaris_mcp.call_tool(
            "codaris_context", {"task": f"{del_sym} in {target_rel}", "budget_tokens": 500, "format": "json"}
        )
        cx_sh_pl, _, _, _ = codaris_mcp.call_tool(
            "codaris_context", {"task": f"function {sh_sym}", "budget_tokens": 500, "format": "json"}
        )
        sr_del_pl, _, _, _ = codaris_mcp.call_tool(
            "codaris_search", {"query": del_sym, "limit": 5, "format": "json"}
        )
        codaris_mcp.close()

        def _codaris_hits_in_target(payload: Any) -> list[dict[str, Any]]:
            if not isinstance(payload, dict):
                return []
            items = (
                payload.get("definitions")
                or payload.get("hits")
                or payload.get("results")
                or payload.get("symbols")
                or payload.get("evidence")
                or []
            )
            return [
                x
                for x in items
                if isinstance(x, dict) and norm_rel_path(str(x.get("path", ""))) == target_rel
            ]

        c_del_fs_hits = _codaris_hits_in_target(fs_del_pl)
        c_sh_fs_hits = _codaris_hits_in_target(fs_sh_pl)
        c_del_cx_hits = [
            x
            for x in _codaris_hits_in_target(cx_del_pl)
            if del_sym in str(x.get("text", "")) or x.get("enclosing") == del_sym
        ]
        c_sh_cx_hits = _codaris_hits_in_target(cx_sh_pl)
        c_del_sr_hits = _codaris_hits_in_target(sr_del_pl)

        c_sh_fs_line = (
            (c_sh_fs_hits[0].get("start_line") or c_sh_fs_hits[0].get("line"))
            if c_sh_fs_hits
            else None
        )
        c_sh_cx_line = (
            (c_sh_cx_hits[0].get("start_line") or c_sh_cx_hits[0].get("line"))
            if c_sh_cx_hits
            else None
        )
        c_stale_discarded_del = (
            cx_del_pl.get("stale_results_discarded") if isinstance(cx_del_pl, dict) else None
        )
        c_stale_discarded_sh = (
            cx_sh_pl.get("stale_results_discarded") if isinstance(cx_sh_pl, dict) else None
        )
        repo_audit["tools"]["codaris"] = {
            "find_symbol_returned_deleted": len(c_del_fs_hits) > 0,
            "context_returned_deleted": len(c_del_cx_hits) > 0,
            "search_returned_deleted": len(c_del_sr_hits) > 0,
            "find_symbol_shifted_line": c_sh_fs_line,
            "context_shifted_line": c_sh_cx_line,
            "expected_new_line": new_ln,
            "returned_stale_line_number": (
                (c_sh_fs_line == old_ln) or (c_sh_cx_line == old_ln)
            ),
            "returned_deleted_symbol_as_existing": (
                len(c_del_fs_hits) > 0 or len(c_del_cx_hits) > 0
            ),
            "stale_results_discarded_in_context": {
                "deleted_query": c_stale_discarded_del,
                "shifted_query": c_stale_discarded_sh,
            },
            "detected_staleness_or_auto_refreshed": bool(
                (c_stale_discarded_del or 0) > 0
                or (c_stale_discarded_sh or 0) > 0
                or (c_sh_fs_line == new_ln)
                or (len(c_del_fs_hits) == 0 and len(c_del_cx_hits) == 0)
            ),
            "raw_find_symbol_deleted_preview": fs_del_raw[:250],
            "raw_find_symbol_shifted_preview": fs_sh_raw[:250],
        }

        # 2) Semble (both warm in-memory index AND fresh CLI/from_path load)
        s_mem_del = [
            r
            for r in semble_idx.search(del_sym, top_k=10)
            if norm_rel_path(str(r.chunk.file_path), tmp_repo) == target_rel
            and del_sym in r.chunk.content
        ]
        s_mem_sh = [
            r
            for r in semble_idx.search(sh_sym, top_k=10)
            if norm_rel_path(str(r.chunk.file_path), tmp_repo) == target_rel
            and sh_sym in r.chunk.content
        ]
        s_mem_sh_line = int(s_mem_sh[0].chunk.start_line) if s_mem_sh else None

        # Also test fresh `SembleIndex.from_path` (what CLI `semble search` does on every call!)
        semble_fresh = SembleIndex.from_path(tmp_repo)
        s_cli_del = [
            r
            for r in semble_fresh.search(del_sym, top_k=10)
            if norm_rel_path(str(r.chunk.file_path), tmp_repo) == target_rel
            and del_sym in r.chunk.content
        ]
        s_cli_sh = [
            r
            for r in semble_fresh.search(sh_sym, top_k=10)
            if norm_rel_path(str(r.chunk.file_path), tmp_repo) == target_rel
            and sh_sym in r.chunk.content
        ]
        s_cli_sh_span = (
            [int(s_cli_sh[0].chunk.start_line), int(s_cli_sh[0].chunk.end_line)]
            if s_cli_sh
            else None
        )
        s_cli_line_accurate = bool(
            s_cli_sh_span and s_cli_sh_span[0] <= new_ln <= s_cli_sh_span[1]
        )
        s_mem_line_stale = bool(
            s_mem_sh
            and int(s_mem_sh[0].chunk.start_line) <= old_ln <= int(s_mem_sh[0].chunk.end_line)
            and not (int(s_mem_sh[0].chunk.start_line) <= new_ln <= int(s_mem_sh[0].chunk.end_line))
        )
        repo_audit["tools"]["semble"] = {
            "warm_memory_returned_deleted": len(s_mem_del) > 0,
            "warm_memory_shifted_start_line": s_mem_sh_line,
            "warm_memory_returned_stale_line": s_mem_line_stale,
            "fresh_cli_returned_deleted": len(s_cli_del) > 0,
            "fresh_cli_shifted_span": s_cli_sh_span,
            "fresh_cli_contains_new_line": s_cli_line_accurate,
            "returned_deleted_symbol_as_existing": len(s_mem_del) > 0,
            "returned_stale_line_number": s_mem_line_stale,
            "detected_staleness_or_auto_refreshed": (
                len(s_cli_del) == 0 and s_cli_line_accurate
            ),
            "mechanism": (
                "Warm in-memory index returns stale chunks; fresh CLI/from_path invocation "
                "re-stats file mtime/size against manifest and incrementally re-chunks modified files."
            ),
        }

        # 3) codebase-memory-mcp (warm server WITHOUT calling index_repository again)
        cbm_del_sg, _, _, _ = cbm_mcp.call_tool(
            "search_graph",
            {"project": cbm_proj, "name_pattern": f".*{re.escape(del_sym)}.*", "format": "json"},
        )
        cbm_sh_sg, _, _, _ = cbm_mcp.call_tool(
            "search_graph",
            {"project": cbm_proj, "name_pattern": f".*{re.escape(sh_sym)}.*", "format": "json"},
        )

        def _cbm_matches_in_target(pl: Any, sym: str) -> list[dict[str, Any]]:
            """Parse both grouped (`groups`) and flat (`rows`) CBM search_graph payloads."""
            if not isinstance(pl, dict):
                return []
            out: list[dict[str, Any]] = []
            cols = pl.get("cols", [])
            if "groups" in pl:
                nidx = cols.index("name") if "name" in cols else 0
                lidx = cols.index("lines") if "lines" in cols else 2
                for grp in pl.get("groups", []):
                    fp = norm_rel_path(str(grp.get("file", "")), tmp_repo)
                    if fp != target_rel:
                        continue
                    prefix = str(grp.get("qn_prefix", ""))
                    for row in grp.get("rows", []):
                        name = str(row[nidx]) if nidx < len(row) else ""
                        if name == sym:
                            qn = f"{prefix}.{name}" if prefix else name
                            lstr = str(row[lidx]) if lidx < len(row) else ""
                            m = re.match(r"(\d+)", lstr)
                            out.append({"qn": qn, "file": fp, "start_line": int(m.group(1)) if m else None})
            elif "rows" in pl:
                fidx = cols.index("file") if "file" in cols else 2
                qidx = cols.index("qn") if "qn" in cols else 0
                lidx = cols.index("lines") if "lines" in cols else 3
                for row in pl["rows"]:
                    if len(row) <= fidx:
                        continue
                    fp = norm_rel_path(str(row[fidx]), tmp_repo)
                    qn = str(row[qidx])
                    if fp == target_rel and qn.endswith(f".{sym}"):
                        lstr = str(row[lidx]) if lidx < len(row) else ""
                        m = re.match(r"(\d+)", lstr)
                        out.append({"qn": qn, "file": fp, "start_line": int(m.group(1)) if m else None})
            return out

        cbm_del_hits = _cbm_matches_in_target(cbm_del_sg, del_sym)
        cbm_sh_hits = _cbm_matches_in_target(cbm_sh_sg, sh_sym)
        cbm_del_snip = None
        if cbm_del_hits:
            cbm_del_snip, _, _, _ = cbm_mcp.call_tool(
                "get_code_snippet",
                {"project": cbm_proj, "qualified_name": cbm_del_hits[0]["qn"], "format": "json"},
            )
        cbm_sh_snip = None
        cbm_sh_reported_line = cbm_sh_hits[0]["start_line"] if cbm_sh_hits else None
        if cbm_sh_hits:
            cbm_sh_snip, _, _, _ = cbm_mcp.call_tool(
                "get_code_snippet",
                {"project": cbm_proj, "qualified_name": cbm_sh_hits[0]["qn"], "format": "json"},
            )
        cbm_mcp.close()

        cbm_snip_drift_del = (
            cbm_del_snip.get("source_drift") if isinstance(cbm_del_snip, dict) else None
        )
        cbm_snip_drift_sh = (
            cbm_sh_snip.get("source_drift") if isinstance(cbm_sh_snip, dict) else None
        )
        cbm_snip_fresh_sh = (
            cbm_sh_snip.get("freshness") if isinstance(cbm_sh_snip, dict) else None
        )
        cbm_snip_action_sh = (
            cbm_sh_snip.get("recommended_action") if isinstance(cbm_sh_snip, dict) else None
        )
        cbm_snip_sh_line = (
            cbm_sh_snip.get("start_line") if isinstance(cbm_sh_snip, dict) else None
        )
        repo_audit["tools"]["codebase_memory_mcp"] = {
            "search_graph_returned_deleted": len(cbm_del_hits) > 0,
            "search_graph_shifted_line": cbm_sh_reported_line,
            "get_code_snippet_deleted_source_drift": cbm_snip_drift_del,
            "get_code_snippet_shifted_line": cbm_snip_sh_line,
            "get_code_snippet_shifted_source_drift": cbm_snip_drift_sh,
            "get_code_snippet_freshness": cbm_snip_fresh_sh,
            "get_code_snippet_recommended_action": cbm_snip_action_sh,
            "expected_new_line": new_ln,
            "returned_deleted_symbol_as_existing": len(cbm_del_hits) > 0,
            "returned_stale_line_number": (cbm_sh_reported_line == old_ln),
            "detected_staleness_or_auto_refreshed": bool(
                cbm_snip_drift_del or cbm_snip_drift_sh
            ),
            "auto_refreshed": bool(
                len(cbm_del_hits) == 0 and cbm_sh_reported_line == new_ln
            ),
            "mechanism": (
                "search_graph returns stale graph entries (deleted symbol + old line numbers) "
                "without auto-refreshing; get_code_snippet flags source_drift=true and "
                "freshness='metadata_changed' with recommended_action='reindex_then_retry' "
                "while still returning the stale line span."
            ),
        }

        # 4) Universal Ctags (static tags file without re-running ctags)
        ctags_del_found = False
        ctags_sh_line = None
        if tags_path.is_file():
            for ln in tags_path.read_text(encoding="utf-8", errors="replace").splitlines():
                if ln.startswith("!"):
                    continue
                parts = ln.split("\t")
                if len(parts) < 3:
                    continue
                sym_name, fpath_tag = parts[0], norm_rel_path(parts[1], tmp_repo)
                if fpath_tag != target_rel:
                    continue
                if sym_name == del_sym:
                    ctags_del_found = True
                if sym_name == sh_sym:
                    m = re.search(r"line:(\d+)", ln)
                    if m:
                        ctags_sh_line = int(m.group(1))
        repo_audit["tools"]["ctags"] = {
            "returned_deleted_symbol_as_existing": ctags_del_found,
            "reported_shifted_line": ctags_sh_line,
            "expected_new_line": new_ln,
            "returned_stale_line_number": (ctags_sh_line == old_ln),
            "detected_staleness_or_auto_refreshed": False,
        }

        # 5) Graphify (static graph without manual `graphify update`)
        gf_del_found = False
        gf_sh_line = None
        for _, nd in gf_G.nodes(data=True):
            sf = norm_rel_path(str(nd.get("source_file", "")), tmp_repo)
            lbl = str(nd.get("label", ""))
            if sf != target_rel:
                continue
            if lbl == del_sym or lbl.endswith(f".{del_sym}") or lbl == f"{del_sym}()":
                gf_del_found = True
            if lbl == sh_sym or lbl.endswith(f".{sh_sym}") or lbl == f"{sh_sym}()":
                src_loc = str(nd.get("source_location", ""))
                m = re.search(r"L(\d+)", src_loc)
                if m:
                    gf_sh_line = int(m.group(1))
        repo_audit["tools"]["graphify"] = {
            "returned_deleted_symbol_as_existing": gf_del_found,
            "reported_shifted_line": gf_sh_line,
            "expected_new_line": new_ln,
            "returned_stale_line_number": (gf_sh_line == old_ln),
            "detected_staleness_or_auto_refreshed": False,
            "mechanism": "Static graph.json requires explicit `graphify update` or running `graphify watch` daemon.",
        }

        results[repo_name] = repo_audit
        for tname, tinfo in repo_audit["tools"].items():
            print(
                f"    [{tname}] del_as_existing={tinfo['returned_deleted_symbol_as_existing']} "
                f"stale_line={tinfo['returned_stale_line_number']} "
                f"detected_or_refreshed={tinfo['detected_staleness_or_auto_refreshed']}"
            )

        safe_rmtree(tmp_repo)

    return {"repos": results}


# ---------------------------------------------------------------------------
# Main Entrypoint
# ---------------------------------------------------------------------------
def main() -> None:
    import argparse

    parser = argparse.ArgumentParser(description="Independent context & architecture benchmark")
    parser.add_argument(
        "--suites",
        default="1,2,3,4",
        help="Comma-separated suite numbers to run (default: 1,2,3,4). Partial runs merge into existing JSON.",
    )
    args = parser.parse_args()
    selected = {s.strip() for s in args.suites.split(",") if s.strip()}

    t_start = time.perf_counter()
    RUN_ROOT.mkdir(parents=True, exist_ok=True)
    OUTPUT_JSON.parent.mkdir(parents=True, exist_ok=True)
    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8-sig"))

    existing: dict[str, Any] = {}
    if OUTPUT_JSON.is_file() and selected != {"1", "2", "3", "4"}:
        existing = json.loads(OUTPUT_JSON.read_text(encoding="utf-8"))

    suite1 = run_suite1_context_budget(manifest) if "1" in selected else existing.get("suite1_context_budget")
    suite2 = run_suite2_repomix_vs_codaris(manifest) if "2" in selected else existing.get("suite2_repomix_vs_codaris")
    suite3 = run_suite3_architecture(manifest) if "3" in selected else existing.get("suite3_architecture")
    suite4 = run_suite4_staleness(manifest) if "4" in selected else existing.get("suite4_staleness")

    total_sec = round(time.perf_counter() - t_start, 2)
    payload = {
        "benchmark": "independent_competitors_context_architecture_staleness",
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "total_runtime_seconds": (
            existing.get("total_runtime_seconds", total_sec)
            if selected != {"1", "2", "3", "4"}
            else total_sec
        ),
        "versions": {
            "codaris": "0.3.0",
            "ripgrep": "16.0.0",
            "codebase_memory_mcp": "0.13.0",
            "semble": "0.9.2",
            "graphifyy": "0.9.137",
            "repowise": "0.66.0",
            "repomix": "1.19.0",
            "ctags": "Universal Ctags 6.2.1",
        },
        "corpora": {
            k: {"repo": v["repo"], "sha": v["sha"], "tracked_files": v["tracked_files"]}
            for k, v in manifest.items()
        },
        "suite1_context_budget": suite1,
        "suite2_repomix_vs_codaris": suite2,
        "suite3_architecture": suite3,
        "suite4_staleness": suite4,
    }
    OUTPUT_JSON.write_text(json.dumps(payload, indent=2), encoding="utf-8")
    print(f"\nDONE in {total_sec}s -> wrote {OUTPUT_JSON}")


if __name__ == "__main__":
    main()
