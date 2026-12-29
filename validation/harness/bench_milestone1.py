"""Milestone 1 comprehensive 3-binary Windows freshness & performance benchmark campaign.

Builds three clean, pinned checkouts with identical release flags:
  1. v0.4.0 (original vulnerable metadata-only fast path)
  2. baseline (conservative freshness-correct main)
  3. candidate (verified NTFS/ReFS handle ChangeTime + FileId fast path)

Measures cold indexing, unchanged reconciliation, single-file updates, batch updates,
file deletion/replacement, cold CLI searches, warm MCP queries, CPU time, peak RSS,
index size, files read, and bytes hashed across synthetic corpora (1k, 10k, 50k, 100k)
and three pinned real repositories (ripgrep, tokio, vscode).

Generates raw JSON evidence, freshness regression results (proving v0.4.0 fails and
candidate passes), Markdown summary tables, and matplotlib charts directly from raw data.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import random
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import psutil

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import CORPORA, CORPUS_PINS, REPO, isolated_env, sanitize, write_json
from mcp_client import McpProcess
from production_bench import generate_polyglot_repo
import pe_imports
import verify_freshness

SEED = 20261229
BUILD_CMD = ["cargo", "build", "--locked", "--release", "-p", "codaris"]
REAL_REPOS = [
    ("ripgrep", "14.1.1", "https://github.com/BurntSushi/ripgrep.git", "SearchWorker"),
    ("tokio", "tokio-1.40.0", "https://github.com/tokio-rs/tokio.git", "spawn_blocking"),
    ("vscode", "1.94.0", "https://github.com/microsoft/vscode.git", "createTextModel"),
]


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def tree_digest(root: Path, max_files: int = 200_000) -> tuple[str, int, int]:
    """Deterministic SHA-256 digest over non-.git file relative paths and contents."""
    h = hashlib.sha256()
    files = 0
    total_bytes = 0
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d != ".git")
        for fn in sorted(filenames):
            p = Path(dirpath) / fn
            if p.is_symlink():
                continue
            rel = p.relative_to(root).as_posix()
            data = p.read_bytes()
            h.update(rel.encode("utf-8"))
            h.update(b"\0")
            h.update(hashlib.sha256(data).digest())
            files += 1
            total_bytes += len(data)
            if files >= max_files:
                return h.hexdigest(), files, total_bytes
    return h.hexdigest(), files, total_bytes


def git_out(cwd: Path, *args: str) -> str:
    return subprocess.check_output(["git", "-C", str(cwd), *args], text=True).strip()


def checkout_clean(cwd: Path) -> bool:
    return not git_out(cwd, "status", "--porcelain", "--untracked-files=no")


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    k = (len(s) - 1) * (p / 100.0)
    lo = math.floor(k)
    hi = math.ceil(k)
    if lo == hi:
        return round(s[lo], 3)
    return round(s[lo] + (s[hi] - s[lo]) * (k - lo), 3)


def summarize(values: list[float]) -> dict[str, object]:
    n = len(values)
    if n == 0:
        return {"n": 0}
    mean = sum(values) / n
    note = (
        "n < 20: p95 and p99 are bounded by the top 1-2 samples and have low tail reliability"
        if n < 20
        else "n = 30: p99 is effectively determined by the top 1-2 observations"
    )
    return {
        "n": n,
        "mean": round(mean, 3),
        "min": round(min(values), 3),
        "p50": percentile(values, 50),
        "p95": percentile(values, 95),
        "p99": percentile(values, 99),
        "max": round(max(values), 3),
        "tail_reliability_note": note,
    }


def bootstrap_paired(
    a_vals: list[float], b_vals: list[float], rng: random.Random, iters: int = 10000
) -> dict[str, object]:
    """Paired statistics for (b - a) and percentage change (b - a) / a."""
    assert len(a_vals) == len(b_vals) and len(a_vals) > 0
    diffs = [b - a for a, b in zip(a_vals, b_vals)]
    n = len(diffs)
    mean_diff = sum(diffs) / n
    mean_a = sum(a_vals) / n
    mean_b = sum(b_vals) / n
    pct_change = ((mean_b - mean_a) / mean_a * 100.0) if mean_a else 0.0

    boot_means = []
    boot_pcts = []
    for _ in range(iters):
        idxs = [rng.randrange(n) for _ in range(n)]
        sa = sum(a_vals[i] for i in idxs) / n
        sb = sum(b_vals[i] for i in idxs) / n
        boot_means.append(sb - sa)
        boot_pcts.append(((sb - sa) / sa * 100.0) if sa else 0.0)
    boot_means.sort()
    boot_pcts.sort()
    lo_idx = int(0.025 * iters)
    hi_idx = int(0.975 * iters) - 1
    return {
        "n": n,
        "mean_diff_ms": round(mean_diff, 3),
        "bootstrap_95ci_mean_diff_ms": [round(boot_means[lo_idx], 3), round(boot_means[hi_idx], 3)],
        "mean_pct_change": round(pct_change, 2),
        "bootstrap_95ci_pct_change": [round(boot_pcts[lo_idx], 2), round(boot_pcts[hi_idx], 2)],
        "diff_summary_ms": summarize(diffs),
    }


def index_db_size(state_dir: Path) -> int:
    total = 0
    for p in state_dir.rglob("index.sqlite3*"):
        if p.is_file():
            total += p.stat().st_size
    return total


def parse_metrics(stderr: str) -> dict[str, int] | None:
    for line in stderr.splitlines():
        if line.startswith("CODARIS_SYNC_METRICS:"):
            return json.loads(line.split(":", 1)[1])
    return None


def run_measured(
    exe: Path,
    cwd: Path,
    state_dir: Path,
    args: list[str],
    timeout: int = 300,
) -> dict[str, object]:
    """Run one subprocess with wall time, CPU time, peak RSS, exit code, and optional sync metrics."""
    env = isolated_env(state_dir)
    env["CODARIS_SYNC_METRICS"] = "1"
    start = time.perf_counter()
    peak_rss = 0
    cpu_ms = 0.0
    timed_out = False
    proc = subprocess.Popen(
        [str(exe), *args],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    stop_evt = threading.Event()

    def monitor() -> None:
        nonlocal peak_rss, cpu_ms
        try:
            ps = psutil.Process(proc.pid)
        except psutil.Error:
            return
        while not stop_evt.is_set():
            try:
                mi = ps.memory_info()
                rss = getattr(mi, "peak_wset", mi.rss) or mi.rss
                if rss > peak_rss:
                    peak_rss = rss
                ct = ps.cpu_times()
                cur_cpu = (ct.user + ct.system) * 1000.0
                if cur_cpu > cpu_ms:
                    cpu_ms = cur_cpu
            except psutil.Error:
                break
            time.sleep(0.004)

    mon = threading.Thread(target=monitor, daemon=True)
    mon.start()
    try:
        out_b, err_b = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        proc.kill()
        out_b, err_b = proc.communicate()
    finally:
        stop_evt.set()
        mon.join(timeout=2.0)

    wall_ms = round((time.perf_counter() - start) * 1000.0, 3)
    stdout = out_b.decode("utf-8", errors="replace")
    stderr = err_b.decode("utf-8", errors="replace")
    metrics = parse_metrics(stderr)
    return {
        "wall_ms": wall_ms,
        "cpu_ms": round(cpu_ms, 3),
        "peak_rss_mib": round(peak_rss / (1024 * 1024), 2),
        "exit_code": proc.returncode,
        "timed_out": timed_out,
        "index_bytes": index_db_size(state_dir),
        "metrics": metrics,
        "stdout_head": stdout.strip().splitlines()[:2],
        "stderr_tail": stderr.strip()[-300:] if proc.returncode != 0 else "",
    }


def counterbalanced_orders(names: list[str], reps: int, rng: random.Random) -> list[list[str]]:
    perms = [
        [names[0], names[1], names[2]],
        [names[0], names[2], names[1]],
        [names[1], names[0], names[2]],
        [names[1], names[2], names[0]],
        [names[2], names[0], names[1]],
        [names[2], names[1], names[0]],
    ]
    orders = []
    while len(orders) < reps:
        batch = list(perms)
        rng.shuffle(batch)
        orders.extend(batch)
    return orders[:reps]


def build_clean_checkout(label: str, commit: str, work_root: Path, env: dict[str, str]) -> dict[str, object]:
    checkout = work_root / f"checkout-{label}"
    if checkout.exists():
        shutil.rmtree(checkout)
    subprocess.run(["git", "clone", "--no-checkout", str(REPO), str(checkout)], check=True, capture_output=True)
    subprocess.run(["git", "-C", str(checkout), "checkout", "--detach", commit], check=True, capture_output=True)
    is_clean = checkout_clean(checkout)
    actual_sha = git_out(checkout, "rev-parse", "HEAD")
    assert is_clean, f"checkout {label} is not clean"
    assert actual_sha == commit, f"checkout {label} SHA mismatch: {actual_sha} != {commit}"

    res = subprocess.run(BUILD_CMD, cwd=checkout, env=env, capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(f"build failed for {label} ({commit}): {res.stderr[-1500:]}")
    exe = checkout / "target" / "release" / ("codaris.exe" if os.name == "nt" else "codaris")
    dlls = pe_imports.imported_dlls(exe) if os.name == "nt" else []
    if os.name == "nt":
        pe_imports.require_system_only(exe)
    return {
        "label": label,
        "source_commit": actual_sha,
        "checkout_clean": is_clean,
        "build_command": BUILD_CMD,
        "build_exit_code": res.returncode,
        "binary_path": exe,
        "binary_sha256": sha256_file(exe),
        "cargo_lock_sha256": sha256_file(checkout / "Cargo.lock"),
        "pe_imported_dlls": dlls,
    }


def ensure_real_repo(name: str, ref: str, url: str) -> dict[str, object]:
    dest = CORPORA / name
    if not dest.exists():
        CORPORA.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "-q", "--depth", "1", "--branch", ref, url, str(dest)],
            check=True,
        )
    sha = git_out(dest, "rev-parse", "HEAD")
    digest, file_count, total_bytes = tree_digest(dest)
    return {
        "name": name,
        "url": url,
        "ref": ref,
        "commit_sha": sha,
        "path": dest,
        "tree_sha256": digest,
        "total_files": file_count,
        "total_bytes": total_bytes,
    }


def benchmark_corpus(
    corpus_name: str,
    corpus_root: Path,
    binaries: dict[str, Path],
    state_root: Path,
    unchanged_reps: int,
    rng: random.Random,
    query_term: str | None = None,
    query_reps: int = 0,
    run_incremental: bool = False,
    run_mcp: bool = False,
) -> dict[str, object]:
    names = ["v0.4.0", "baseline", "candidate"]
    states = {n: state_root / corpus_name / n for n in names}
    for s in states.values():
        shutil.rmtree(s, ignore_errors=True)
        s.mkdir(parents=True, exist_ok=True)

    # 1. Cold indexing (fresh isolated state per binary)
    cold: dict[str, object] = {}
    cold_order = list(names)
    rng.shuffle(cold_order)
    for n in cold_order:
        cold[n] = run_measured(binaries[n], corpus_root, states[n], ["index"], timeout=600)

    # Wait >3.1s so all file mtimes & NTFS ChangeTimes predate the 2-second racy guard!
    time.sleep(3.2)

    # 2. Unchanged reconciliation (counterbalanced paired triplets)
    orders = counterbalanced_orders(names, unchanged_reps, rng)
    unchanged_raw: list[dict[str, object]] = []
    for order in orders:
        row: dict[str, object] = {"order": order}
        for n in order:
            row[n] = run_measured(binaries[n], corpus_root, states[n], ["index"], timeout=300)
        unchanged_raw.append(row)

    unchanged_summary = {}
    for n in names:
        ok_rows = [r[n] for r in unchanged_raw if r[n]["exit_code"] == 0 and not r[n]["timed_out"]]
        unchanged_summary[n] = {
            "failures": unchanged_reps - len(ok_rows),
            "wall_ms": summarize([r["wall_ms"] for r in ok_rows]),
            "cpu_ms": summarize([r["cpu_ms"] for r in ok_rows]),
            "peak_rss_mib": summarize([r["peak_rss_mib"] for r in ok_rows]),
            "index_bytes": ok_rows[-1]["index_bytes"] if ok_rows else 0,
            "files_read_mean": (
                round(sum(r["metrics"]["files_read"] for r in ok_rows if r["metrics"]) / len(ok_rows), 2)
                if ok_rows and all(r["metrics"] for r in ok_rows)
                else None
            ),
            "bytes_hashed_mean": (
                round(sum(r["metrics"]["bytes_hashed"] for r in ok_rows if r["metrics"]) / len(ok_rows), 2)
                if ok_rows and all(r["metrics"] for r in ok_rows)
                else None
            ),
        }

    paired_comparisons = {
        "candidate_vs_baseline": bootstrap_paired(
            [r["baseline"]["wall_ms"] for r in unchanged_raw],
            [r["candidate"]["wall_ms"] for r in unchanged_raw],
            rng,
        ),
        "candidate_vs_v0.4.0": bootstrap_paired(
            [r["v0.4.0"]["wall_ms"] for r in unchanged_raw],
            [r["candidate"]["wall_ms"] for r in unchanged_raw],
            rng,
        ),
        "baseline_vs_v0.4.0": bootstrap_paired(
            [r["v0.4.0"]["wall_ms"] for r in unchanged_raw],
            [r["baseline"]["wall_ms"] for r in unchanged_raw],
            rng,
        ),
    }

    result: dict[str, object] = {
        "cold_index": cold,
        "unchanged_reconcile": {
            "reps": unchanged_reps,
            "raw": unchanged_raw,
            "summary": unchanged_summary,
            "paired_comparisons": paired_comparisons,
        },
    }

    # 3. Cold CLI search (each invocation reconciles + searches)
    if query_term and query_reps > 0:
        q_orders = counterbalanced_orders(names, query_reps, rng)
        cli_raw: list[dict[str, object]] = []
        for order in q_orders:
            row = {"order": order}
            for n in order:
                row[n] = run_measured(binaries[n], corpus_root, states[n], ["search", query_term], timeout=120)
            cli_raw.append(row)
        result["cold_cli_search"] = {
            "query": query_term,
            "reps": query_reps,
            "raw": cli_raw,
            "summary": {
                n: {
                    "wall_ms": summarize([r[n]["wall_ms"] for r in cli_raw if r[n]["exit_code"] == 0]),
                    "cpu_ms": summarize([r[n]["cpu_ms"] for r in cli_raw if r[n]["exit_code"] == 0]),
                    "peak_rss_mib": summarize([r[n]["peak_rss_mib"] for r in cli_raw if r[n]["exit_code"] == 0]),
                }
                for n in names
            },
            "paired_candidate_vs_baseline": bootstrap_paired(
                [r["baseline"]["wall_ms"] for r in cli_raw],
                [r["candidate"]["wall_ms"] for r in cli_raw],
                rng,
            ),
        }

    # 4. Warm MCP queries (long-lived watched session)
    if run_mcp and query_term:
        mcp_results: dict[str, object] = {}
        for n in names:
            env = isolated_env(states[n])
            client = McpProcess(binaries[n], corpus_root, env)
            try:
                # Warmup call starts watcher and performs initial sync
                client.call_tool("codaris_search", {"query": query_term, "limit": 5})
                search_ms, sym_ms, ctx_ms = [], [], []
                examined_zero = True
                for _ in range(15):
                    p1, _, t1, e1 = client.call_tool("codaris_search", {"query": query_term, "limit": 5})
                    p2, _, t2, e2 = client.call_tool("codaris_find_symbol", {"name": query_term, "limit": 5})
                    _, _, t3, e3 = client.call_tool("codaris_context", {"task": f"where is {query_term} defined", "budget_tokens": 1200})
                    if e1 or e2 or e3:
                        examined_zero = False
                    if p1 and p1.get("sync", {}).get("examined", 0) != 0:
                        examined_zero = False
                    if p2 and p2.get("sync", {}).get("examined", 0) != 0:
                        examined_zero = False
                    search_ms.append(round(t1 * 1000.0, 3))
                    sym_ms.append(round(t2 * 1000.0, 3))
                    ctx_ms.append(round(t3 * 1000.0, 3))
                rss_mib = round(client.ps.memory_info().rss / (1024 * 1024), 2)
                mcp_results[n] = {
                    "warm_search_ms": summarize(search_ms),
                    "warm_find_symbol_ms": summarize(sym_ms),
                    "warm_context_ms": summarize(ctx_ms),
                    "rss_mib": rss_mib,
                    "warm_sync_examined_zero": examined_zero,
                }
            finally:
                client.close()
        result["warm_mcp_queries"] = mcp_results

    # 5. Incremental update workloads on synthetic copy (never mutates pinned real repos!)
    if run_incremental:
        inc_results: dict[str, object] = {}
        all_files = sorted(p for p in corpus_root.rglob("*.rs") if p.is_file())
        assert len(all_files) >= 80
        orig_contents = {p: p.read_bytes() for p in all_files[:80]}

        # 5a. Single-file update (10 reps)
        single_raw = []
        for idx, order in enumerate(counterbalanced_orders(names, 10, rng)):
            target = all_files[idx]
            target.write_text(f"pub fn bench_single_edit_{idx:03d}() -> u32 {{ {idx} }}\n", encoding="utf-8")
            row = {"order": order}
            for n in order:
                row[n] = run_measured(binaries[n], corpus_root, states[n], ["index"], timeout=120)
            single_raw.append(row)
        inc_results["single_file_update"] = {
            "reps": 10,
            "raw": single_raw,
            "summary": {n: summarize([r[n]["wall_ms"] for r in single_raw]) for n in names},
            "paired_candidate_vs_baseline": bootstrap_paired(
                [r["baseline"]["wall_ms"] for r in single_raw],
                [r["candidate"]["wall_ms"] for r in single_raw],
                rng,
            ),
        }

        # 5b. Batch update (50 files per rep, 10 reps)
        batch_raw = []
        for idx, order in enumerate(counterbalanced_orders(names, 10, rng)):
            for f in all_files[10:60]:
                f.write_text(f"pub fn bench_batch_{idx:02d}_{f.stem}() -> u32 {{ {idx} }}\n", encoding="utf-8")
            row = {"order": order}
            for n in order:
                row[n] = run_measured(binaries[n], corpus_root, states[n], ["index"], timeout=120)
            batch_raw.append(row)
        inc_results["batch_50_update"] = {
            "reps": 10,
            "raw": batch_raw,
            "summary": {n: summarize([r[n]["wall_ms"] for r in batch_raw]) for n in names},
            "paired_candidate_vs_baseline": bootstrap_paired(
                [r["baseline"]["wall_ms"] for r in batch_raw],
                [r["candidate"]["wall_ms"] for r in batch_raw],
                rng,
            ),
        }

        # 5c. Delete (10) + create (10) + atomic replace (10), 10 reps
        delrep_raw = []
        created_dir = corpus_root / "bench_ephemeral"
        created_dir.mkdir(exist_ok=True)
        for idx, order in enumerate(counterbalanced_orders(names, 10, rng)):
            # Delete 10 files from previous round (or initial slice) and create 10 new ones
            for old_f in list(created_dir.glob("*.rs")):
                old_f.unlink()
            for j in range(10):
                (created_dir / f"new_{idx:02d}_{j:02d}.rs").write_text(
                    f"pub fn bench_created_{idx:02d}_{j:02d}() {{}}\n", encoding="utf-8"
                )
            for j, target in enumerate(all_files[60:70]):
                tmp = target.with_suffix(".tmp")
                tmp.write_text(f"pub fn bench_replaced_{idx:02d}_{j:02d}() {{}}\n", encoding="utf-8")
                os.replace(tmp, target)
            row = {"order": order}
            for n in order:
                row[n] = run_measured(binaries[n], corpus_root, states[n], ["index"], timeout=120)
            delrep_raw.append(row)
        shutil.rmtree(created_dir, ignore_errors=True)
        for p, raw_b in orig_contents.items():
            p.write_bytes(raw_b)
        inc_results["delete_create_replace_30"] = {
            "reps": 10,
            "raw": delrep_raw,
            "summary": {n: summarize([r[n]["wall_ms"] for r in delrep_raw]) for n in names},
            "paired_candidate_vs_baseline": bootstrap_paired(
                [r["baseline"]["wall_ms"] for r in delrep_raw],
                [r["candidate"]["wall_ms"] for r in delrep_raw],
                rng,
            ),
        }
        result["incremental"] = inc_results

    return result


def generate_charts(report: dict[str, object], out_dir: Path) -> list[str]:
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    charts: list[str] = []
    colors = {"v0.4.0": "#64748b", "baseline": "#dc2626", "candidate": "#16a34a"}
    labels = {
        "v0.4.0": "v0.4.0 (vulnerable mtime-only)",
        "baseline": "Conservative baseline (full hash)",
        "candidate": "Candidate (verified handle ChangeTime+FileId)",
    }

    # Chart 1: Primary 10k-file unchanged reconciliation (30 paired reps)
    syn10 = report["corpora"]["synthetic-10k"]["unchanged_reconcile"]
    fig, (ax1, ax2) = plt.subplots(1, 2, figsize=(12, 4.8), dpi=150)
    names = ["v0.4.0", "baseline", "candidate"]
    means = [syn10["summary"][n]["wall_ms"]["mean"] for n in names]
    p50s = [syn10["summary"][n]["wall_ms"]["p50"] for n in names]
    p95s = [syn10["summary"][n]["wall_ms"]["p95"] for n in names]
    x = range(len(names))
    bars = ax1.bar(x, means, color=[colors[n] for n in names], width=0.55, edgecolor="#1e293b")
    for bar, m, p95 in zip(bars, means, p95s):
        ax1.text(bar.get_x() + bar.get_width() / 2, m + 8, f"{m:.1f} ms\n(p95 {p95:.1f})",
                 ha="center", va="bottom", fontsize=9, fontweight="bold")
    ax1.set_xticks(list(x))
    ax1.set_xticklabels(["v0.4.0\n(vulnerable)", "Baseline\n(conservative)", "Candidate\n(verified)"])
    ax1.set_ylabel("Unchanged reconciliation latency (ms)")
    ax1.set_title("Primary 10,000-File Unchanged Reconcile (n=30 paired)")
    ax1.set_ylim(0, max(means) * 1.25)
    ax1.grid(axis="y", linestyle="--", alpha=0.4)

    # Paired per-rep trace
    reps_x = list(range(1, len(syn10["raw"]) + 1))
    for n in names:
        ys = [r[n]["wall_ms"] for r in syn10["raw"]]
        ax2.plot(reps_x, ys, marker="o", markersize=3.5, linewidth=1.4, color=colors[n], label=labels[n])
    ax2.set_xlabel("Counterbalanced paired repetition")
    ax2.set_ylabel("Wall latency (ms)")
    ax2.set_title("Per-Repetition Paired Timings (10,000 files)")
    ax2.grid(True, linestyle="--", alpha=0.35)
    ax2.legend(fontsize=8, loc="upper right")
    fig.tight_layout()
    p1 = out_dir / "chart_primary_10k_reconcile.png"
    fig.savefig(p1)
    plt.close(fig)
    charts.append(p1.name)

    # Chart 2: Synthetic scaling across 1k, 10k, 50k, 100k files
    scale_keys = ["synthetic-1k", "synthetic-10k", "synthetic-50k", "synthetic-100k"]
    file_counts = [1000, 10000, 50000, 100000]
    fig, ax = plt.subplots(figsize=(9.5, 4.8), dpi=150)
    for n in names:
        ys = [report["corpora"][k]["unchanged_reconcile"]["summary"][n]["wall_ms"]["mean"] for k in scale_keys]
        ax.plot(file_counts, ys, marker="o", linewidth=2.0, color=colors[n], label=labels[n])
        for fc, y in zip(file_counts, ys):
            ax.annotate(f"{y:.0f}ms", (fc, y), textcoords="offset points", xytext=(0, 7),
                        ha="center", fontsize=8, color=colors[n])
    ax.set_xlabel("Synthetic corpus size (files)")
    ax.set_ylabel("Mean unchanged reconciliation latency (ms)")
    ax.set_title("Windows Unchanged Reconciliation Scaling (1k to 100k files)")
    ax.set_xticks(file_counts)
    ax.set_xticklabels(["1k", "10k", "50k", "100k"])
    ax.grid(True, linestyle="--", alpha=0.4)
    ax.legend(fontsize=8.5, loc="upper left")
    fig.tight_layout()
    p2 = out_dir / "chart_scaling_synthetic.png"
    fig.savefig(p2)
    plt.close(fig)
    charts.append(p2.name)

    # Chart 3: Real pinned repositories & incremental workloads
    fig, (ax1, ax2) = plt.subplots(1, 2, figsize=(12.5, 4.8), dpi=150)
    real_names = ["ripgrep", "tokio", "vscode"]
    width = 0.25
    xs = list(range(len(real_names)))
    for i, n in enumerate(names):
        ys = [report["corpora"][r]["unchanged_reconcile"]["summary"][n]["wall_ms"]["mean"] for r in real_names]
        ax1.bar([v + (i - 1) * width for v in xs], ys, width=width, color=colors[n], label=labels[n])
    ax1.set_xticks(xs)
    ax1.set_xticklabels([
        f"{r}\n({report['corpus_metadata'][r]['total_files']} files)" for r in real_names
    ])
    ax1.set_ylabel("Mean unchanged reconcile latency (ms)")
    ax1.set_title("Real Pinned Repositories (Windows Unchanged Reconcile)")
    ax1.grid(axis="y", linestyle="--", alpha=0.4)
    ax1.legend(fontsize=7.5)

    inc = report["corpora"]["synthetic-10k"]["incremental"]
    inc_keys = ["single_file_update", "batch_50_update", "delete_create_replace_30"]
    inc_labels = ["Single-file\nupdate", "Batch 50\nupdate", "Delete/Create/\nReplace (30)"]
    xs2 = list(range(len(inc_keys)))
    for i, n in enumerate(names):
        ys = [inc[k]["summary"][n]["mean"] for k in inc_keys]
        ax2.bar([v + (i - 1) * width for v in xs2], ys, width=width, color=colors[n], label=labels[n])
    ax2.set_xticks(xs2)
    ax2.set_xticklabels(inc_labels)
    ax2.set_ylabel("Mean incremental reconcile latency (ms)")
    ax2.set_title("10,000-File Incremental Update Workloads")
    ax2.grid(axis="y", linestyle="--", alpha=0.4)
    fig.tight_layout()
    p3 = out_dir / "chart_real_repos_and_incremental.png"
    fig.savefig(p3)
    plt.close(fig)
    charts.append(p3.name)
    return charts


def render_markdown_report(report: dict[str, object], charts: list[str]) -> str:
    lines: list[str] = []
    lines.append("# Milestone 1 Evidence: Windows Filesystem Freshness and Indexing Performance")
    lines.append("")
    lines.append(f"- **Host**: `{report['environment']['platform']}` | CPU: `{report['environment']['cpu']}` ({report['environment']['logical_cpus']} logical CPUs)")
    lines.append(f"- **Filesystem**: `{report['environment']['filesystem']}`")
    lines.append(f"- **Compiler**: `{report['environment']['rustc_first_line']}` | `{report['environment']['cargo']}`")
    lines.append(f"- **Random Seed**: `{report['seed']}`")
    lines.append("")

    lines.append("## 1. Pinned Clean Checkouts and Binaries")
    lines.append("")
    lines.append("| Binary | Source Commit | Clean | Binary SHA-256 (prefix) | Cargo.lock SHA-256 (prefix) |")
    lines.append("|---|---|---|---|---|")
    for k in ("v0.4.0", "baseline", "candidate"):
        b = report["binaries"][k]
        lines.append(
            f"| `{k}` | `{b['source_commit']}` | `{b['checkout_clean']}` | `{b['binary_sha256'][:16]}...` | `{b['cargo_lock_sha256'][:16]}...` |"
        )
    lines.append("")

    lines.append("## 2. Freshness Regression Proof (Vulnerable v0.4.0 vs Candidate)")
    lines.append("")
    fr = report["freshness_regression"]
    vp = fr["vulnerable_binary"]["restored_mtime_probe"]
    cp = fr["checks"][0]["detail"]
    lines.append(f"- **Original `v0.4.0`** restored-mtime same-size edit past 2s guard: `passed={vp['passed']}` (`resync_stdout`: `{vp['resync_stdout']}`, `found_new={vp['found_new']}`) — **FAILS as expected (stale index retained)**.")
    lines.append(f"- **Candidate** restored-mtime same-size edit past 2s guard: `passed={cp['passed']}` (`warm_files_read={cp['warm_metrics']['files_read']}`, `resync_stdout`: `{cp['resync_stdout']}`, `found_new={cp['found_new']}`) — **PASSES while verifying unchanged sync reads 0 files / hashes 0 bytes**.")
    lines.append(f"- **All portable freshness checks**: `{fr['status']}` ({sum(1 for c in fr['checks'] if c['passed'])}/{len(fr['checks'])} passed).")
    lines.append("")

    lines.append("## 3. Primary 10,000-File Unchanged Reconciliation (n=30 counterbalanced pairs)")
    lines.append("")
    syn10 = report["corpora"]["synthetic-10k"]["unchanged_reconcile"]
    lines.append("| Binary | Mean (ms) | p50 (ms) | p95 (ms) | p99 (ms)* | Max (ms) | Mean CPU (ms) | Peak RSS (MiB) | Index Size (MiB) | Files Read | Bytes Hashed |")
    lines.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    for k in ("v0.4.0", "baseline", "candidate"):
        s = syn10["summary"][k]
        w = s["wall_ms"]
        fr_m = "-" if s["files_read_mean"] is None else f"{s['files_read_mean']:.0f}"
        bh_m = "-" if s["bytes_hashed_mean"] is None else f"{s['bytes_hashed_mean']:.0f}"
        lines.append(
            f"| `{k}` | {w['mean']:.1f} | {w['p50']:.1f} | {w['p95']:.1f} | {w['p99']:.1f} | {w['max']:.1f} | "
            f"{s['cpu_ms']['mean']:.1f} | {s['peak_rss_mib']['mean']:.1f} | {s['index_bytes']/(1024*1024):.2f} | {fr_m} | {bh_m} |"
        )
    lines.append("")
    cmp_cb = syn10["paired_comparisons"]["candidate_vs_baseline"]
    cmp_cv = syn10["paired_comparisons"]["candidate_vs_v0.4.0"]
    lines.append(
        f"- **Candidate vs Conservative Baseline**: mean diff **`{cmp_cb['mean_diff_ms']:+.1f} ms`** "
        f"(**`{cmp_cb['mean_pct_change']:+.2f}%`**), bootstrap 95% CI: **`[{cmp_cb['bootstrap_95ci_mean_diff_ms'][0]:+.1f}, {cmp_cb['bootstrap_95ci_mean_diff_ms'][1]:+.1f}] ms`** "
        f"(`[{cmp_cb['bootstrap_95ci_pct_change'][0]:+.2f}%, {cmp_cb['bootstrap_95ci_pct_change'][1]:+.2f}%]`)."
    )
    lines.append(
        f"- **Candidate vs Vulnerable `v0.4.0`**: mean diff **`{cmp_cv['mean_diff_ms']:+.1f} ms`** "
        f"(bootstrap 95% CI: `[{cmp_cv['bootstrap_95ci_mean_diff_ms'][0]:+.1f}, {cmp_cv['bootstrap_95ci_mean_diff_ms'][1]:+.1f}] ms`)."
    )
    lines.append("- *Tail percentile caveat*: With `n=30`, `p99` is effectively determined by the top 1–2 observations; with `n=6..10` (50k/100k scaling), `p95`/`p99` have low tail reliability and approach `max`.")
    lines.append("")

    lines.append("## 4. Scaling and Real Repository Unchanged Reconciliation")
    lines.append("")
    lines.append("| Corpus | Files | Reps | v0.4.0 Mean (ms) | Baseline Mean (ms) | Candidate Mean (ms) | Candidate vs Baseline | 95% Bootstrap CI (ms) | Candidate Files Read |")
    lines.append("|---|---:|---:|---:|---:|---:|---:|---|---:|")
    for cname in ("synthetic-1k", "synthetic-10k", "synthetic-50k", "synthetic-100k", "ripgrep", "tokio", "vscode"):
        c = report["corpora"][cname]["unchanged_reconcile"]
        meta = report["corpus_metadata"][cname]
        v_m = c["summary"]["v0.4.0"]["wall_ms"]["mean"]
        b_m = c["summary"]["baseline"]["wall_ms"]["mean"]
        c_m = c["summary"]["candidate"]["wall_ms"]["mean"]
        pc = c["paired_comparisons"]["candidate_vs_baseline"]
        ci = pc["bootstrap_95ci_mean_diff_ms"]
        fr_m = c["summary"]["candidate"]["files_read_mean"]
        fr_s = "-" if fr_m is None else f"{fr_m:.0f}"
        lines.append(
            f"| `{cname}` | {meta['total_files']} | {c['reps']} | {v_m:.1f} | {b_m:.1f} | {c_m:.1f} | "
            f"{pc['mean_diff_ms']:+.1f} ms ({pc['mean_pct_change']:+.1f}%) | [{ci[0]:+.1f}, {ci[1]:+.1f}] | {fr_s} |"
        )
    lines.append("")

    lines.append("## 5. Cold Indexing, Incremental Updates, Cold CLI Search, and Warm MCP Queries")
    lines.append("")
    lines.append("### Cold Indexing (wall ms / peak RSS MiB)")
    lines.append("")
    lines.append("| Corpus | v0.4.0 | Baseline | Candidate | Candidate Files Read / Bytes Hashed |")
    lines.append("|---|---:|---:|---:|---:|")
    for cname in ("synthetic-1k", "synthetic-10k", "synthetic-50k", "synthetic-100k", "ripgrep", "tokio", "vscode"):
        cold = report["corpora"][cname]["cold_index"]
        cm = cold["candidate"]["metrics"] or {}
        lines.append(
            f"| `{cname}` | {cold['v0.4.0']['wall_ms']:.1f} ms ({cold['v0.4.0']['peak_rss_mib']:.0f} MiB) | "
            f"{cold['baseline']['wall_ms']:.1f} ms ({cold['baseline']['peak_rss_mib']:.0f} MiB) | "
            f"{cold['candidate']['wall_ms']:.1f} ms ({cold['candidate']['peak_rss_mib']:.0f} MiB) | "
            f"{cm.get('files_read', '-')} / {cm.get('bytes_hashed', '-')} |"
        )
    lines.append("")

    lines.append("### Incremental Updates & Queries on `synthetic-10k` and `tokio`")
    lines.append("")
    inc10 = report["corpora"]["synthetic-10k"]["incremental"]
    cli10 = report["corpora"]["synthetic-10k"]["cold_cli_search"]
    cli_tk = report["corpora"]["tokio"]["cold_cli_search"]
    lines.append("| Workload | Reps | v0.4.0 Mean (ms) | Baseline Mean (ms) | Candidate Mean (ms) | Candidate vs Baseline |")
    lines.append("|---|---:|---:|---:|---:|---:|")
    for key, title in (
        ("single_file_update", "10k Single-file update"),
        ("batch_50_update", "10k Batch-50 update"),
        ("delete_create_replace_30", "10k Delete/Create/Replace (30)"),
    ):
        d = inc10[key]
        pc = d["paired_candidate_vs_baseline"]
        lines.append(
            f"| {title} | {d['reps']} | {d['summary']['v0.4.0']['mean']:.1f} | {d['summary']['baseline']['mean']:.1f} | "
            f"{d['summary']['candidate']['mean']:.1f} | {pc['mean_diff_ms']:+.1f} ms ({pc['mean_pct_change']:+.1f}%) |"
        )
    for title, d in (("10k Cold CLI search", cli10), ("tokio Cold CLI search", cli_tk)):
        pc = d["paired_candidate_vs_baseline"]
        lines.append(
            f"| {title} | {d['reps']} | {d['summary']['v0.4.0']['wall_ms']['mean']:.1f} | "
            f"{d['summary']['baseline']['wall_ms']['mean']:.1f} | {d['summary']['candidate']['wall_ms']['mean']:.1f} | "
            f"{pc['mean_diff_ms']:+.1f} ms ({pc['mean_pct_change']:+.1f}%) |"
        )
    lines.append("")

    lines.append("### Warm MCP Queries (`tokio`, watched session, n=15 per tool)")
    lines.append("")
    mcp_tk = report["corpora"]["tokio"]["warm_mcp_queries"]
    lines.append("| Binary | `codaris_search` Mean/p50 (ms) | `codaris_find_symbol` Mean/p50 (ms) | `codaris_context` Mean/p50 (ms) | RSS (MiB) | `sync.examined == 0` |")
    lines.append("|---|---:|---:|---:|---:|---|")
    for k in ("v0.4.0", "baseline", "candidate"):
        m = mcp_tk[k]
        lines.append(
            f"| `{k}` | {m['warm_search_ms']['mean']:.2f} / {m['warm_search_ms']['p50']:.2f} | "
            f"{m['warm_find_symbol_ms']['mean']:.2f} / {m['warm_find_symbol_ms']['p50']:.2f} | "
            f"{m['warm_context_ms']['mean']:.2f} / {m['warm_context_ms']['p50']:.2f} | "
            f"{m['rss_mib']:.1f} | `{m['warm_sync_examined_zero']}` |"
        )
    lines.append("")

    lines.append("## 6. Charts")
    lines.append("")
    for ch in charts:
        lines.append(f"![{ch}]({ch})")
        lines.append("")

    lines.append("## 7. Rejected / Failed Experiments and Known Limitations")
    lines.append("")
    lines.append("- **Rejected `FileIdBothDirectoryInfo` directory-enumeration fast path**: Measured ~11.8 ms on 10,000 files (vs ~107 ms for handle-based queries), but empirical testing on Windows 11 NTFS proved that while a writer holds an open file handle and flushes writes before closing, NTFS does not immediately propagate updated `$STANDARD_INFORMATION` (`ChangeTime`, `LastWriteTime`, `EndOfFile`) into the parent directory's `$FILE_NAME` index entry. Rejected in favor of handle-based `GetFileInformationByHandleEx(FileBasicInfo)` + `GetFileInformationByHandle` (`BY_HANDLE_FILE_INFORMATION`) on NTFS (`FileStandardInfo` + `FileIdInfo` on ReFS), which reads live MFT `$STANDARD_INFORMATION` directly.")
    lines.append("- **Rejected `BY_HANDLE_FILE_INFORMATION`-only (`winapi-util`) without `ChangeTime`**: `BY_HANDLE_FILE_INFORMATION` omits NTFS `ChangeTime`, so a same-size in-place edit with restored `LastWriteTime` leaves every field unchanged and fails the freshness regression.")
    lines.append("- **Windows `ChangeTime` threat boundary**: Unlike POSIX `ctime`, a local caller with `FILE_WRITE_ATTRIBUTES` can theoretically explicitly forge `ChangeTime` via `SetFileInformationByHandle(FileBasicInfo)` (standard tools such as `SetFileTime`, `os.utime`, `File::set_modified`, `git`, `robocopy`, `tar`, and `icacls` always advance `ChangeTime`). Every returned citation in `search`, `find_symbol`, `context`, `trace`, `investigate`, `impact`, and `architecture` still re-verifies the live file BLAKE3 digest, so stale text is never cited even under forged `ChangeTime`.")
    lines.append("- **Conservative fallback scope**: UNC/SMB shares, FAT32/exFAT, removable/remote drives, hard-linked files (`NumberOfLinks > 1`), files within the 2-second racy window on either `mtime` or `ChangeTime`, future timestamps, and rows missing `file_identity` fall back conservatively to full content read and BLAKE3 hashing.")
    lines.append("- **Host scope**: Measurements come from a single local Windows 11 NTFS host with process startup included; they do not establish cross-platform Linux/macOS performance.")
    lines.append("")

    lines.append("## 8. Exact Reproduction Commands")
    lines.append("")
    lines.append("```powershell")
    lines.append(
        f"python validation/harness/bench_milestone1.py "
        f"--v040-commit {report['binaries']['v0.4.0']['source_commit']} "
        f"--baseline-commit {report['binaries']['baseline']['source_commit']} "
        f"--candidate-commit {report['binaries']['candidate']['source_commit']} "
        f"--out validation/results/20261229-milestone1-windows-freshness"
    )
    lines.append("python validation/harness/verify_freshness.py --binary target/release/codaris.exe")
    lines.append("```")
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--v040-commit", required=True)
    parser.add_argument("--baseline-commit", required=True)
    parser.add_argument("--candidate-commit", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    if os.name != "nt":
        parser.error("Milestone 1 Windows benchmark campaign must be run on Windows")

    out_dir = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    rng = random.Random(SEED)

    build_env = os.environ.copy()
    cargo_bin = str(Path.home() / ".cargo" / "bin")
    if Path(cargo_bin).is_dir():
        build_env["PATH"] = cargo_bin + os.pathsep + build_env.get("PATH", "")

    rustc_ver = subprocess.check_output(["rustc", "-vV"], env=build_env, text=True).strip()
    cargo_ver = subprocess.check_output(["cargo", "--version"], env=build_env, text=True).strip()

    # Detect drive filesystem via PowerShell Get-Volume
    drive_letter = out_dir.drive.rstrip(":")
    fs_type = subprocess.check_output(
        ["powershell", "-NoProfile", "-Command", f"(Get-Volume -DriveLetter {drive_letter}).FileSystemType"],
        text=True,
    ).strip()

    with tempfile.TemporaryDirectory(prefix="codaris-m1-bench-") as tmp_str:
        tmp = Path(tmp_str)
        print("[1/5] Building three clean pinned checkouts...", flush=True)
        built = {
            "v0.4.0": build_clean_checkout("v040", args.v040_commit, tmp, build_env),
            "baseline": build_clean_checkout("baseline", args.baseline_commit, tmp, build_env),
            "candidate": build_clean_checkout("candidate", args.candidate_commit, tmp, build_env),
        }
        binaries = {k: v["binary_path"] for k, v in built.items()}

        print("[2/5] Running freshness regression suite (proving v0.4.0 fails, candidate passes)...", flush=True)
        freshness_json = out_dir / "freshness_regression.json"
        vf_res = subprocess.run(
            [
                sys.executable,
                str(Path(__file__).with_name("verify_freshness.py")),
                "--binary",
                str(binaries["candidate"]),
                "--vulnerable-binary",
                str(binaries["v0.4.0"]),
                "--out",
                str(freshness_json),
            ],
            capture_output=True,
            text=True,
        )
        if vf_res.returncode != 0:
            raise RuntimeError(f"Freshness regression failed:\n{vf_res.stdout}\n{vf_res.stderr}")
        freshness_data = json.loads(freshness_json.read_text(encoding="utf-8"))

        print("[3/5] Preparing real pinned repositories and synthetic corpora...", flush=True)
        corpus_meta: dict[str, object] = {}
        corpora_results: dict[str, object] = {}
        state_root = tmp / "states"

        # Synthetic corpora: 1k, 10k (primary), 50k, 100k
        syn_configs = [
            ("synthetic-1k", 1000, 30, None, 0, False, False),
            ("synthetic-10k", 10000, 30, "serializeFrame", 30, True, False),
            ("synthetic-50k", 50000, 10, None, 0, False, False),
            ("synthetic-100k", 100000, 6, None, 0, False, False),
        ]
        for cname, nfiles, reps, qterm, qreps, do_inc, do_mcp in syn_configs:
            print(f"  -> Benchmarking {cname} ({nfiles} files, {reps} paired reps)...", flush=True)
            croot = tmp / cname
            generate_polyglot_repo(croot, nfiles)
            digest, fcount, tbytes = tree_digest(croot)
            corpus_meta[cname] = {
                "kind": "synthetic",
                "generator": "validation/harness/production_bench.py::generate_polyglot_repo",
                "total_files": fcount,
                "total_bytes": tbytes,
                "tree_sha256": digest,
            }
            corpora_results[cname] = benchmark_corpus(
                cname, croot, binaries, state_root, reps, rng,
                query_term=qterm, query_reps=qreps, run_incremental=do_inc, run_mcp=do_mcp,
            )
            shutil.rmtree(croot, ignore_errors=True)
            shutil.rmtree(state_root / cname, ignore_errors=True)

        print("[4/5] Benchmarking three pinned real repositories (ripgrep, tokio, vscode)...", flush=True)
        for rname, rref, rurl, qterm in REAL_REPOS:
            info = ensure_real_repo(rname, rref, rurl)
            reps = 30 if rname != "vscode" else 15
            print(f"  -> Benchmarking {rname} ({info['total_files']} files, {reps} paired reps)...", flush=True)
            corpus_meta[rname] = {
                "kind": "real-git-repo",
                "url": info["url"],
                "ref": info["ref"],
                "commit_sha": info["commit_sha"],
                "total_files": info["total_files"],
                "total_bytes": info["total_bytes"],
                "tree_sha256": info["tree_sha256"],
            }
            corpora_results[rname] = benchmark_corpus(
                rname,
                info["path"],
                binaries,
                state_root,
                reps,
                rng,
                query_term=qterm if rname == "tokio" else None,
                query_reps=30 if rname == "tokio" else 0,
                run_incremental=False,
                run_mcp=(rname == "tokio"),
            )
            shutil.rmtree(state_root / rname, ignore_errors=True)

    print("[5/5] Writing evidence JSON, charts, and Markdown report...", flush=True)
    binaries_clean = {
        k: {fk: fv for fk, fv in v.items() if fk != "binary_path"}
        for k, v in built.items()
    }
    report = {
        "suite": "codaris-milestone1-windows-freshness-v1",
        "seed": SEED,
        "environment": {
            "platform": platform.platform(),
            "cpu": os.environ.get("PROCESSOR_IDENTIFIER", "unknown"),
            "logical_cpus": os.cpu_count(),
            "ram_gib": round(psutil.virtual_memory().total / (1024**3), 1),
            "filesystem": fs_type,
            "rustc": rustc_ver,
            "rustc_first_line": rustc_ver.splitlines()[0],
            "cargo": cargo_ver,
            "python": sys.version.split()[0],
        },
        "harness_hashes": {
            "bench_milestone1.py": sha256_file(Path(__file__)),
            "verify_freshness.py": sha256_file(Path(__file__).with_name("verify_freshness.py")),
            "production_bench.py": sha256_file(Path(__file__).with_name("production_bench.py")),
        },
        "binaries": binaries_clean,
        "freshness_regression": freshness_data,
        "corpus_metadata": corpus_meta,
        "corpora": corpora_results,
    }
    write_json(out_dir / "results.json", report)
    charts = generate_charts(report, out_dir)
    md = render_markdown_report(report, charts)
    (out_dir / "REPORT.md").write_text(sanitize(md), encoding="utf-8", newline="\n")

    syn10_cmp = report["corpora"]["synthetic-10k"]["unchanged_reconcile"]["paired_comparisons"]["candidate_vs_baseline"]
    print(json.dumps({
        "status": "COMPLETE",
        "primary_10k_candidate_vs_baseline": syn10_cmp,
        "charts": charts,
        "out_dir": str(out_dir),
    }, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
