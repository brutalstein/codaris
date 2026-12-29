"""Offline cross-platform production benchmark suite for Codaris.

Measures real end-to-end performance and semantic accuracy on the native release
binary across four suites:
  A. Cold indexing & incremental refresh throughput (real repo + 1k/5k/10k polyglot repos)
  B. Warm MCP server p50/p95/p99 latency across all 14 DB-backed MCP tools
  C. Semantic accuracy & tail-latency checks (ambient scan, false-completeness,
     possible dispatch, .d.ts constants, unbuilt workspace packages, sibling Python libs)
  D. Concurrent multi-reader/writer SQLite durability

Zero network access, zero live LLM sessions, zero personal paths in saved JSON.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from common import REPO, environment, isolated_env, percentiles, sha256_file, write_json
from mcp_client import McpProcess

try:
    import psutil
except ImportError:
    psutil = None


def run_measured(
    argv: list[str], cwd: Path, env: dict[str, str], timeout: int = 300
) -> tuple[subprocess.CompletedProcess[str], float, float]:
    """Run subprocess and measure wall time (ms) and peak RSS (MB, best-effort)."""
    start = time.perf_counter()
    peak_rss = 0
    proc = subprocess.Popen(
        argv,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    ps_proc = None
    if psutil is not None:
        try:
            ps_proc = psutil.Process(proc.pid)
        except Exception:
            ps_proc = None

    stdout_chunks: list[str] = []
    stderr_chunks: list[str] = []
    if ps_proc is not None:
        while proc.poll() is None:
            try:
                rss = ps_proc.memory_info().rss
                if rss > peak_rss:
                    peak_rss = rss
            except Exception:
                pass
            if time.perf_counter() - start > timeout:
                proc.kill()
                raise TimeoutError(f"Command timed out after {timeout}s: {argv}")
            time.sleep(0.01)
    out, err = proc.communicate(timeout=timeout)
    elapsed_ms = (time.perf_counter() - start) * 1000.0
    stdout_chunks.append(out or "")
    stderr_chunks.append(err or "")
    completed = subprocess.CompletedProcess(
        argv, proc.returncode, "".join(stdout_chunks), "".join(stderr_chunks)
    )
    return completed, round(elapsed_ms, 2), round(peak_rss / (1024 * 1024), 2)


def db_size_mb(state_dir: Path) -> float:
    total = 0
    for p in state_dir.rglob("index.sqlite3*"):
        if p.is_file():
            total += p.stat().st_size
    return round(total / (1024 * 1024), 3)


def generate_polyglot_repo(root: Path, count: int) -> dict[str, int]:
    """Generate a realistic polyglot repository with real imports, classes, functions,
    call chains, comments, and multiple modules across 9 languages."""
    root.mkdir(parents=True, exist_ok=True)
    # Create a few top-level manifests & docs so architecture/overview do real work
    (root / "README.md").write_text(
        "# Synthetic Enterprise Monorepo\n\n"
        "- `services/auth`: authentication and token validation.\n"
        "- `services/billing`: invoice calculation and ledger settlement.\n"
        "- `services/search`: inverted index, query parser, and ranker.\n"
        "- `packages/sdk`: TypeScript client SDK and retry middleware.\n"
        "- `libs/analytics`: Python reporting pipelines and anomaly detectors.\n",
        encoding="utf-8",
    )
    (root / "Cargo.toml").write_text(
        '[package]\nname = "enterprise-core"\nversion = "0.1.0"\nedition = "2021"\n',
        encoding="utf-8",
    )
    (root / "package.json").write_text(
        json.dumps(
            {
                "name": "enterprise-workspace",
                "private": True,
                "workspaces": ["packages/*"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (root / "tsconfig.json").write_text(
        json.dumps(
            {
                "compilerOptions": {
                    "target": "ES2022",
                    "module": "ESNext",
                    "moduleResolution": "Bundler",
                    "strict": True,
                }
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    modules = [
        ("services/auth", "rs"),
        ("services/billing", "rs"),
        ("services/search", "rs"),
        ("packages/sdk", "ts"),
        ("packages/web", "js"),
        ("libs/analytics", "py"),
        ("services/gateway", "go"),
        ("services/ledger", "java"),
        ("native/codec", "c"),
    ]
    created: dict[str, int] = {}
    for mod_dir, _ in modules:
        (root / mod_dir).mkdir(parents=True, exist_ok=True)

    # Anchor files for deterministic trace/investigate/search queries
    (root / "packages/sdk/pipeline.ts").write_text(
        "export interface Transport {\n"
        "  dispatch(payload: string): number;\n"
        "}\n"
        "export class HttpTransport implements Transport {\n"
        "  dispatch(payload: string): number {\n"
        "    return serializeFrame(payload);\n"
        "  }\n"
        "}\n"
        "export function serializeFrame(body: string): number {\n"
        "  return persistLedger(body.length);\n"
        "}\n"
        "export function persistLedger(bytes: number): number {\n"
        "  return bytes * 2 + 1;\n"
        "}\n"
        "export function submitOrder(transport: HttpTransport, item: string): number {\n"
        "  return transport.dispatch(item);\n"
        "}\n",
        encoding="utf-8",
    )
    (root / "libs/analytics/scorer.py").write_text(
        "class ScoreEngine:\n"
        "    def evaluate(self, value: int) -> int:\n"
        "        return normalize_metric(value)\n\n"
        "def normalize_metric(raw: int) -> int:\n"
        "    return commit_snapshot(raw + 7)\n\n"
        "def commit_snapshot(score: int) -> int:\n"
        "    return score * 3\n\n"
        "def run_scoring_pipeline(engine: ScoreEngine, value: int) -> int:\n"
        "    return engine.evaluate(value)\n",
        encoding="utf-8",
    )

    remaining = max(0, count - 6)
    for i in range(remaining):
        mod_dir, ext = modules[i % len(modules)]
        bucket = i // len(modules)
        sub = root / mod_dir / f"shard_{bucket % 16:02d}"
        sub.mkdir(parents=True, exist_ok=True)
        prev = max(0, i - len(modules))
        path = sub / f"unit_{i:05d}.{ext}"
        if ext == "rs":
            body = (
                f"// Module unit {i} handles request routing and checksum validation.\n"
                f"pub struct WorkerConfig{i:05d} {{\n"
                f"    pub timeout_ms: u64,\n"
                f"    pub retry_budget: usize,\n"
                f"    pub shard_key: u32,\n"
                f"}}\n\n"
                f"impl WorkerConfig{i:05d} {{\n"
                f"    pub fn new(shard_key: u32) -> Self {{\n"
                f"        Self {{ timeout_ms: 2500, retry_budget: 3, shard_key }}\n"
                f"    }}\n\n"
                f"    pub fn validate_token_{i:05d}(&self, input: &str) -> bool {{\n"
                f"        !input.is_empty() && input.len() < (self.retry_budget * 64 + {i % 17 + 1})\n"
                f"    }}\n"
                f"}}\n\n"
                f"pub fn compute_ledger_hash_{i:05d}(seed: u64, delta: u64) -> u64 {{\n"
                f"    let cfg = WorkerConfig{i:05d}::new({i % 97});\n"
                f"    if cfg.validate_token_{i:05d}(\"session-token\") {{\n"
                f"        seed.wrapping_mul(31).wrapping_add(delta + {prev})\n"
                f"    }} else {{\n"
                f"        delta\n"
                f"    }}\n"
                f"}}\n"
            )
        elif ext == "ts":
            imp = (
                f'import {{ transformPayload{prev:05d} }} from "./unit_{prev:05d}";\n'
                if i >= len(modules) and (bucket % 16) == ((prev // len(modules)) % 16)
                else 'import { serializeFrame } from "../pipeline";\n'
            )
            call_line = (
                f"  const prior = transformPayload{prev:05d}(raw);\n"
                if "transformPayload" in imp
                else "  const prior = serializeFrame(raw);\n"
            )
            body = (
                f"{imp}"
                f"// SDK adapter {i} for streaming retry orchestration.\n"
                f"export interface AdapterState{i:05d} {{\n"
                f"  readonly attempt: number;\n"
                f"  readonly endpoint: string;\n"
                f"}}\n\n"
                f"export function transformPayload{i:05d}(raw: string): number {{\n"
                f"{call_line}"
                f"  return prior + raw.length + {i % 13};\n"
                f"}}\n\n"
                f"export class RetryClient{i:05d} {{\n"
                f"  execute(state: AdapterState{i:05d}): number {{\n"
                f"    return transformPayload{i:05d}(state.endpoint) + state.attempt;\n"
                f"  }}\n"
                f"}}\n"
            )
        elif ext == "js":
            body = (
                f"// Web view controller {i} for checkout hydration.\n"
                f"export function formatCurrency{i:05d}(cents, locale) {{\n"
                f"  const whole = Math.floor(cents / 100);\n"
                f"  return `${{locale}}:${{whole}}.{i % 99}`;\n"
                f"}}\n\n"
                f"export class ViewModel{i:05d} {{\n"
                f"  constructor(label) {{ this.label = label; }}\n"
                f"  renderTotal(cents) {{ return formatCurrency{i:05d}(cents, this.label); }}\n"
                f"}}\n"
            )
        elif ext == "py":
            body = (
                f'"""Analytics worker {i} for anomaly detection and window aggregation."""\n'
                f"from libs.analytics.scorer import normalize_metric\n\n"
                f"class WindowAggregator{i:05d}:\n"
                f"    def __init__(self, limit: int = {i % 32 + 4}) -> None:\n"
                f"        self.limit = limit\n\n"
                f"    def aggregate_{i:05d}(self, values: list[int]) -> int:\n"
                f"        total = sum(values[: self.limit])\n"
                f"        return normalize_metric(total)\n\n"
                f"def detect_spike_{i:05d}(samples: list[int]) -> bool:\n"
                f"    agg = WindowAggregator{i:05d}()\n"
                f"    return agg.aggregate_{i:05d}(samples) > {i % 50 + 10}\n"
            )
        elif ext == "go":
            body = (
                f"package gateway\n\n"
                f"// RoutePolicy{i:05d} enforces rate limits on ingress routes.\n"
                f"type RoutePolicy{i:05d} struct {{\n"
                f"    Burst int\n"
                f"    Quota int\n"
                f"}}\n\n"
                f"func CheckIngress{i:05d}(p RoutePolicy{i:05d}, reqs int) bool {{\n"
                f"    return reqs <= p.Burst + p.Quota + {i % 7}\n"
                f"}}\n"
            )
        elif ext == "java":
            body = (
                f"package com.enterprise.ledger;\n\n"
                f"public final class LedgerEntry{i:05d} {{\n"
                f"    private final long amount;\n"
                f"    public LedgerEntry{i:05d}(long amount) {{ this.amount = amount; }}\n"
                f"    public long settleBalance{i:05d}(long fee) {{\n"
                f"        return this.amount - fee + {i % 11};\n"
                f"    }}\n"
                f"}}\n"
            )
        else:
            body = (
                f"/* Native codec routine {i} for checksum framing. */\n"
                f"typedef struct {{ unsigned int crc; unsigned int len; }} FrameHeader{i:05d};\n"
                f"unsigned int decode_frame_{i:05d}(const FrameHeader{i:05d}* hdr) {{\n"
                f"    return hdr ? (hdr->crc ^ (hdr->len + {i % 29}u)) : 0u;\n"
                f"}}\n"
            )
        path.write_text(body, encoding="utf-8")
        created[ext] = created.get(ext, 0) + 1
    return created


def bench_cold_indexing(exe: Path, work_root: Path) -> dict:
    results: dict = {}

    # 1. Real codaris repository
    real_state = work_root / "state-real-codaris"
    real_env = isolated_env(real_state)
    proc, cold_ms, peak_rss = run_measured([str(exe), "index"], REPO, real_env)
    assert proc.returncode == 0, proc.stderr
    proc_u, unchanged_ms, _ = run_measured([str(exe), "index"], REPO, real_env)
    assert proc_u.returncode == 0, proc_u.stderr
    results["real_codaris_repo"] = {
        "cold_index_ms": cold_ms,
        "unchanged_reconcile_ms": unchanged_ms,
        "peak_rss_mb": peak_rss,
        "db_size_mb": db_size_mb(real_state),
        "stdout": proc.stdout.strip(),
    }

    # 2. Polyglot synthetic scaling (1k, 5k, 10k)
    polyglot_repos: dict[int, tuple[Path, Path]] = {}
    for size in (1000, 5000, 10000):
        repo_dir = work_root / f"polyglot-{size}"
        state_dir = work_root / f"state-polyglot-{size}"
        lang_counts = generate_polyglot_repo(repo_dir, size)
        env = isolated_env(state_dir)

        proc, cold_ms, peak_rss = run_measured([str(exe), "index"], repo_dir, env)
        assert proc.returncode == 0, proc.stderr

        proc_u, unchanged_ms, _ = run_measured([str(exe), "index"], repo_dir, env)
        assert proc_u.returncode == 0, proc_u.stderr

        # Single-file incremental refresh
        target_file = repo_dir / "services/auth/shard_00/unit_00000.rs"
        orig = target_file.read_text(encoding="utf-8")
        target_file.write_text(orig + "\n// updated once\n", encoding="utf-8")
        proc_r1, refresh_1_ms, _ = run_measured(
            [str(exe), "refresh", "services/auth/shard_00/unit_00000.rs"],
            repo_dir,
            env,
        )
        assert proc_r1.returncode == 0, proc_r1.stderr

        # 50-file batch refresh
        batch_paths: list[str] = []
        for idx in range(0, min(50 * 9, size - 6), 9):
            bucket = idx // 9
            rel = f"services/auth/shard_{bucket % 16:02d}/unit_{idx:05d}.rs"
            fp = repo_dir / rel
            if fp.exists():
                fp.write_text(
                    fp.read_text(encoding="utf-8") + "\n// batch edit\n",
                    encoding="utf-8",
                )
                batch_paths.append(rel)
        proc_r50, refresh_50_ms, _ = run_measured(
            [str(exe), "refresh", *batch_paths], repo_dir, env
        )
        assert proc_r50.returncode == 0, proc_r50.stderr

        files_per_sec = round(size / (cold_ms / 1000.0), 1) if cold_ms > 0 else 0.0
        results[f"polyglot_{size}"] = {
            "files": size,
            "languages": lang_counts,
            "cold_index_ms": cold_ms,
            "files_per_sec": files_per_sec,
            "unchanged_reconcile_ms": unchanged_ms,
            "refresh_1_file_ms": refresh_1_ms,
            "refresh_batch_files": len(batch_paths),
            "refresh_batch_ms": refresh_50_ms,
            "peak_rss_mb": peak_rss,
            "db_size_mb": db_size_mb(state_dir),
        }
        polyglot_repos[size] = (repo_dir, state_dir)

    return results, polyglot_repos


def bench_warm_mcp(
    exe: Path, repo_dir: Path, state_dir: Path, label: str, reps: int = 12
) -> dict:
    env = isolated_env(state_dir)
    client = McpProcess(exe, repo_dir, env)
    issue_report = (
        "Bug: RetryClient00003 fails to validate session tokens when ledger settlement "
        "runs after serializeFrame returns negative offsets.\n"
        "Steps to reproduce:\n"
        "1. Call submitOrder(transport, payload) in packages/sdk/pipeline.ts.\n"
        "2. HttpTransport.dispatch invokes serializeFrame and persistLedger.\n"
        "3. Meanwhile compute_ledger_hash_00000 in services/auth/shard_00/unit_00000.rs "
        "rejects valid tokens whenever retry_budget overflows.\n"
        "Expected: token validation and ledger hash succeed consistently across retries.\n"
    )
    if label == "real_codaris_repo":
        issue_report = (
            "Bug: architecture queries rebuild the entire import graph from indexed text "
            "on every MCP request, causing 180ms median latency.\n"
            "In crates/codaris-index/src/architecture/mod.rs, architecture_in_db calls "
            "Graph::read and Words::read without checking SQLite data_version.\n"
            "Also in crates/codaris-mcp/src/lib.rs, codaris_rank and codaris_overview bypass "
            "the warm watcher session and trigger full synchronize scans.\n"
            "Expected: warm MCP calls reuse cached models and avoid full workspace walks.\n"
        )
        tool_cases = [
            ("codaris_search", {"query": "cached_connect", "limit": 8}),
            ("codaris_find_symbol", {"name": "architecture_in_db", "limit": 8}),
            ("codaris_symbols", {"path": "crates/codaris-mcp/src/lib.rs"}),
            ("codaris_context_ident", "codaris_context", {"task": "where is cached_connect defined", "budget_tokens": 1500}),
            ("codaris_context_concept", "codaris_context", {"task": "how does SQLite connection caching invalidate on database change", "budget_tokens": 1500}),
            ("codaris_context_report", "codaris_context", {"task": issue_report, "budget_tokens": 2000}),
            ("codaris_rank", {"query": "SQLite connection cache and watcher reconcile", "limit": 10}),
            ("codaris_benchmark", {"query": "SQLite connection cache", "limit": 10}),
            ("codaris_overview", {}),
            ("codaris_architecture_overview", "codaris_architecture", {"budget_tokens": 2000}),
            ("codaris_architecture_word", "codaris_architecture", {"about": "how does MCP talk to the index", "budget_tokens": 2000}),
            ("codaris_impact", {"path": "crates/codaris-core/src/lib.rs", "depth": 2, "limit": 10}),
            ("codaris_blast_radius", {"path": "crates/codaris-core/src/lib.rs", "depth": 2, "limit": 10}),
            ("codaris_graph_symbol", {"symbol": "codaris_core::storage_dir", "limit": 10}),
            ("codaris_refresh_semantic", {}),
        ]
    else:
        tool_cases = [
            ("codaris_search", {"query": "compute_ledger_hash_00000", "limit": 8}),
            ("codaris_find_symbol", {"name": "compute_ledger_hash_00000", "limit": 8}),
            ("codaris_symbols", {"path": "services/auth/shard_00/unit_00000.rs"}),
            ("codaris_context_ident", "codaris_context", {"task": "where is serializeFrame defined", "budget_tokens": 1500}),
            ("codaris_context_concept", "codaris_context", {"task": "invoice ledger checksum validation and token retry", "budget_tokens": 1500}),
            ("codaris_context_report", "codaris_context", {"task": issue_report, "budget_tokens": 2000}),
            ("codaris_rank", {"query": "validate session token ledger hash retry", "limit": 10}),
            ("codaris_benchmark", {"query": "validate session token ledger hash", "limit": 10}),
            ("codaris_overview", {}),
            ("codaris_architecture_overview", "codaris_architecture", {"budget_tokens": 2000}),
            ("codaris_architecture_word", "codaris_architecture", {"about": "how does sdk dispatch to ledger", "budget_tokens": 2000}),
            ("codaris_trace_callers", "codaris_trace", {"relationship": "callers", "symbol": "serializeFrame", "format": "json"}),
            ("codaris_investigate_ends", "codaris_investigate", {"from": "submitOrder", "to": "persistLedger", "budget_tokens": 1500, "format": "json"}),
            ("codaris_investigate_word", "codaris_investigate", {"question": "how does submitOrder reach persistLedger", "budget_tokens": 1500, "format": "json"}),
            ("codaris_impact", {"path": "packages/sdk/pipeline.ts", "depth": 2, "limit": 10}),
            ("codaris_blast_radius", {"path": "packages/sdk/pipeline.ts", "depth": 2, "limit": 10}),
            ("codaris_graph_symbol", {"symbol": "serializeFrame", "limit": 10}),
            ("codaris_refresh_semantic", {}),
        ]

    try:
        # Warmup watcher + index
        _, _, first_s, err = client.call_tool("codaris_search", {"query": "warmup_probe", "limit": 1})
        assert not err, "Initial MCP warmup failed"
        time.sleep(0.15)

        timings: dict[str, dict] = {}
        for item in tool_cases:
            if len(item) == 2:
                case_name, args = item
                tool_name = case_name
            else:
                case_name, tool_name, args = item

            samples_ms: list[float] = []
            examined_values: list[int] = []
            errors = 0
            # 1 untimed warmup per tool to measure true steady-state warm latency
            payload_w, _, warm_s, err_w = client.call_tool(tool_name, args)
            first_call_ms = round(warm_s * 1000.0, 2)
            if err_w:
                errors += 1
            for _ in range(reps):
                payload, _, sec, is_err = client.call_tool(tool_name, args)
                samples_ms.append(round(sec * 1000.0, 2))
                if is_err:
                    errors += 1
                if isinstance(payload, dict) and isinstance(payload.get("sync"), dict):
                    ex = payload["sync"].get("examined")
                    if isinstance(ex, int):
                        examined_values.append(ex)

            stats = percentiles(samples_ms)
            entry = {
                "first_call_ms": first_call_ms,
                "p50_ms": round(stats["p50"], 2),
                "p95_ms": round(stats["p95"], 2),
                "p99_ms": round(stats["p99"], 2),
                "mean_ms": round(stats["mean"], 2),
                "min_ms": round(stats["min"], 2),
                "max_ms": round(stats["max"], 2),
                "errors": errors,
            }
            if examined_values:
                entry["warm_sync_examined_max"] = max(examined_values)
            timings[case_name] = entry

        mem = client.memory()
        return {
            "warmup_s": round(first_s, 4),
            "reps": reps,
            "server_rss_mb": round(mem.get("rss", 0) / (1024 * 1024), 2),
            "tools": timings,
        }
    finally:
        client.close()


def bench_semantic_accuracy_and_speed(exe: Path, work_root: Path) -> dict:
    """Measure accuracy & latency on the exact roadmap weaknesses:
    1. Ambient scan latency (350 TS files, 1 declare module)
    2. Multi-hop false completeness (3 opaque barriers + 1 clean negative)
    3. Possible dispatch recall (high-freq method name >300 files, abstract-implements-interface,
       .py/.pyi stub twin, TS arrow-field method)
    4. .d.ts constant function declaration beside .js
    5. Unbuilt workspace package nested dist/esm/types
    6. Sibling Python monorepo package import resolution
    """
    repo = work_root / "semantic-suite"
    state = work_root / "state-semantic-suite"
    repo.mkdir(parents=True, exist_ok=True)
    env = isolated_env(state)

    (repo / "package.json").write_text(
        json.dumps(
            {
                "name": "semantic-monorepo",
                "private": True,
                "workspaces": ["packages/*"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (repo / "tsconfig.json").write_text(
        json.dumps(
            {
                "compilerOptions": {
                    "target": "ES2022",
                    "module": "NodeNext",
                    "moduleResolution": "NodeNext",
                    "strict": True,
                }
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    # 350 filler TS files mentioning `set` (exceeds MAX_HOLDERS = 300) + 1 ambient file
    filler_dir = repo / "src/noise"
    filler_dir.mkdir(parents=True, exist_ok=True)
    for i in range(350):
        (filler_dir / f"noise_{i:03d}.ts").write_text(
            f"// Noise module {i} mentioning set for frequency test\n"
            f"export function helper_{i:03d}(set: number): number {{\n"
            f"  const value = set + {i};\n"
            f"  return value * 2;\n"
            f"}}\n",
            encoding="utf-8",
        )
    (repo / "src/ambient.d.ts").write_text(
        'declare module "virtual:config" {\n'
        "  export const buildId: string;\n"
        "}\n",
        encoding="utf-8",
    )

    # Case 1: Multi-hop false completeness (untyped receiver, dynamic callback, unresolved pass, clean negative)
    (repo / "src/completeness.ts").write_text(
        "export function finalSink(): number { return 42; }\n"
        "export function hiddenMid(): number { return finalSink(); }\n"
        "export function startUntyped(box: any): number {\n"
        "  return box.hiddenMid();\n"
        "}\n"
        "export function applyCallback(cb: any): number {\n"
        "  return cb();\n"
        "}\n"
        "export function startCallback(cb: any): number {\n"
        "  return applyCallback(cb);\n"
        "}\n"
        "export function startUnresolvedPass(obj: any): any {\n"
        "  return obj.missingHandler;\n"
        "}\n"
        "export function isolatedAlpha(): number { return 1; }\n"
        "export function isolatedBeta(): number { return 2; }\n",
        encoding="utf-8",
    )

    # Case 2: High-frequency method override (`set` appears in 350+ files)
    (repo / "src/highfreq.ts").write_text(
        "export function highFreqSink(): void {}\n"
        "export class StoreBase {\n"
        "  set(v: number): void {}\n"
        "}\n"
        "export class StoreChild extends StoreBase {\n"
        "  set(v: number): void { highFreqSink(); }\n"
        "}\n"
        "export function writeStore(s: StoreBase): void {\n"
        "  s.set(1);\n"
        "}\n",
        encoding="utf-8",
    )

    # Case 3: Abstract class implementing interface + arrow-field method override
    (repo / "src/dispatch_iface.ts").write_text(
        "export function ifaceSink(): number { return 9; }\n"
        "export function arrowSink(): number { return 10; }\n"
        "export interface Executor {\n"
        "  execute(): number;\n"
        "}\n"
        "export abstract class AbstractExecutor implements Executor {\n"
        "  abstract execute(): number;\n"
        "}\n"
        "export class ConcreteExecutor extends AbstractExecutor {\n"
        "  execute(): number { return ifaceSink(); }\n"
        "}\n"
        "export class ArrowExecutor extends AbstractExecutor {\n"
        "  execute = (): number => arrowSink();\n"
        "}\n"
        "export function invokeExecutor(e: Executor): number {\n"
        "  return e.execute();\n"
        "}\n",
        encoding="utf-8",
    )

    # Case 4: .d.ts constant function declaration beside .js
    dts_dir = repo / "src/dts_const"
    dts_dir.mkdir(parents=True, exist_ok=True)
    (dts_dir / "runner.js").write_text(
        "export function runExec(cmd) { return cmd.length; }\n",
        encoding="utf-8",
    )
    (dts_dir / "runner.d.ts").write_text(
        "export interface ExecFn {\n"
        "  (cmd: string): number;\n"
        "}\n"
        "export declare const runExec: ExecFn;\n",
        encoding="utf-8",
    )
    (dts_dir / "caller.ts").write_text(
        'import { runExec } from "./runner.js";\n'
        "export function launchJob(): number {\n"
        '  return runExec("build");\n'
        "}\n",
        encoding="utf-8",
    )

    # Case 5: Unbuilt workspace package with nested dist/esm/types
    ws_core = repo / "packages/core"
    (ws_core / "src/sub").mkdir(parents=True, exist_ok=True)
    (ws_core / "package.json").write_text(
        json.dumps(
            {
                "name": "@acme/core",
                "version": "1.0.0",
                "main": "./dist/esm/types/sub/util.d.ts",
                "exports": {
                    ".": "./dist/esm/types/sub/util.d.ts",
                    "./util": "./dist/esm/types/sub/util.d.ts",
                },
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (ws_core / "src/sub/util.ts").write_text(
        "export function coreUtil(x: number): number { return x + 100; }\n",
        encoding="utf-8",
    )
    ws_app = repo / "packages/app"
    (ws_app / "src").mkdir(parents=True, exist_ok=True)
    (ws_app / "package.json").write_text(
        json.dumps(
            {
                "name": "@acme/app",
                "version": "1.0.0",
                "dependencies": {"@acme/core": "workspace:*"},
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (ws_app / "src/main.ts").write_text(
        'import { coreUtil } from "@acme/core/util";\n'
        "export function runApp(): number { return coreUtil(5); }\n",
        encoding="utf-8",
    )

    # Case 6: Python .py / .pyi stub twin dispatch
    py_stub = repo / "py/cachelib"
    py_stub.mkdir(parents=True, exist_ok=True)
    (py_stub / "__init__.py").write_text(
        "class CacheBase:\n"
        "    def evict(self, key: str) -> None:\n"
        "        pass\n\n"
        "def trigger_evict(cache: CacheBase, key: str) -> None:\n"
        "    cache.evict(key)\n",
        encoding="utf-8",
    )
    (py_stub / "__init__.pyi").write_text(
        "class CacheBase:\n"
        "    def evict(self, key: str) -> None: ...\n\n"
        "def trigger_evict(cache: CacheBase, key: str) -> None: ...\n",
        encoding="utf-8",
    )
    (repo / "py/app_cache.py").write_text(
        "from py.cachelib import CacheBase\n\n"
        "def py_stub_sink() -> int:\n"
        "    return 77\n\n"
        "class LruCache(CacheBase):\n"
        "    def evict(self, key: str) -> None:\n"
        "        py_stub_sink()\n",
        encoding="utf-8",
    )

    # Case 7: Sibling Python monorepo package (`libs/alpha/src/alpha/...`)
    (repo / "libs/alpha/src/alpha").mkdir(parents=True, exist_ok=True)
    (repo / "libs/alpha/pyproject.toml").write_text(
        '[project]\nname = "alpha"\nversion = "0.1.0"\n',
        encoding="utf-8",
    )
    (repo / "libs/alpha/src/alpha/__init__.py").write_text("", encoding="utf-8")
    (repo / "libs/alpha/src/alpha/engine.py").write_text(
        "def compute_alpha(n: int) -> int:\n    return n * 11\n",
        encoding="utf-8",
    )
    (repo / "apps/worker").mkdir(parents=True, exist_ok=True)
    (repo / "apps/worker/job.py").write_text(
        "from alpha.engine import compute_alpha\n\n"
        "def execute_job(n: int) -> int:\n"
        "    return compute_alpha(n)\n",
        encoding="utf-8",
    )

    # Index the suite
    proc, index_ms, _ = run_measured([str(exe), "index"], repo, env)
    assert proc.returncode == 0, proc.stderr

    # Run inside persistent MCP process to measure cold first query, post-edit query, and accuracy
    client = McpProcess(exe, repo, env)
    checks: dict[str, dict] = {}
    try:
        _, _, _, err = client.call_tool("codaris_search", {"query": "warmup", "limit": 1})
        assert not err

        # Timing 1: Cold first TS semantic query (hits scan_ambient!)
        p_cold, _, t_cold_s, e_cold = client.call_tool(
            "codaris_trace",
            {"relationship": "callees", "symbol": "launchJob", "format": "json"},
        )
        cold_ts_ms = round(t_cold_s * 1000.0, 2)

        # Timing 2: Warm repeat TS semantic query
        _, _, t_warm_s, _ = client.call_tool(
            "codaris_trace",
            {"relationship": "callees", "symbol": "launchJob", "format": "json"},
        )
        warm_ts_ms = round(t_warm_s * 1000.0, 2)

        # Timing 3: Edit 1 filler file and run TS semantic query (tests Program::renew ambient retention!)
        (filler_dir / "noise_000.ts").write_text(
            "// edited once\nexport function helper_000(set: number): number { return set + 99; }\n",
            encoding="utf-8",
        )
        time.sleep(0.35)
        _, _, t_edit_s, _ = client.call_tool(
            "codaris_trace",
            {"relationship": "callees", "symbol": "launchJob", "format": "json"},
        )
        after_edit_ts_ms = round(t_edit_s * 1000.0, 2)

        def row_targets(row: dict) -> list[dict]:
            return row.get("to") if isinstance(row.get("to"), list) else []

        # Accuracy Check 1: .d.ts constant function declaration
        dts_rows = (p_cold or {}).get("rows", []) if isinstance(p_cold, dict) else []
        checks["dts_constant_function"] = {
            "passed": (not e_cold) and any(
                r.get("tier") in ("inferred", "possible", "compiler")
                and any(
                    "runner" in str(t.get("path", "")) or "runExec" in str(t.get("name", ""))
                    for t in row_targets(r)
                )
                for r in dts_rows
            ),
            "rows": len(dts_rows),
        }

        # Accuracy Check 2: Unbuilt workspace package (nested dist/esm/types)
        p_ws, _, _, e_ws = client.call_tool(
            "codaris_trace",
            {"relationship": "callees", "symbol": "runApp", "format": "json"},
        )
        ws_rows = (p_ws or {}).get("rows", []) if isinstance(p_ws, dict) else []
        checks["unbuilt_workspace_nested_dist"] = {
            "passed": (not e_ws) and any(
                any("packages/core/src/sub/util.ts" in str(t.get("path", "")) for t in row_targets(r))
                for r in ws_rows
            ),
            "rows": len(ws_rows),
        }

        # Accuracy Check 3: Sibling Python monorepo package
        p_py, _, _, e_py = client.call_tool(
            "codaris_trace",
            {"relationship": "callees", "symbol": "execute_job", "format": "json"},
        )
        py_rows = (p_py or {}).get("rows", []) if isinstance(p_py, dict) else []
        checks["sibling_python_package"] = {
            "passed": (not e_py) and any(
                any("libs/alpha/src/alpha/engine.py" in str(t.get("path", "")) for t in row_targets(r))
                for r in py_rows
            ),
            "rows": len(py_rows),
        }

        # Accuracy Checks 4-7: Multi-hop false completeness
        for check_name, src_sym, dst_sym, expect_complete in (
            ("completeness_untyped_receiver", "startUntyped", "finalSink", False),
            ("completeness_dynamic_callback", "startCallback", "finalSink", False),
            ("completeness_unresolved_pass", "startUnresolvedPass", "finalSink", False),
            ("completeness_clean_negative", "isolatedAlpha", "isolatedBeta", True),
        ):
            p_inv, _, _, e_inv = client.call_tool(
                "codaris_investigate",
                {"from": src_sym, "to": dst_sym, "budget_tokens": 1500, "format": "json"},
            )
            val = (p_inv or {}).get("searched_every_known_step") if isinstance(p_inv, dict) else None
            checks[check_name] = {
                "passed": (not e_inv) and (val is expect_complete),
                "expected_complete": expect_complete,
                "actual_complete": val,
            }

        # Accuracy Checks 8-11: Possible dispatch recall
        for check_name, src_sym, dst_sym in (
            ("dispatch_high_freq_method_name", "writeStore", "highFreqSink"),
            ("dispatch_abstract_implements_interface", "invokeExecutor", "ifaceSink"),
            ("dispatch_ts_arrow_field_method", "invokeExecutor", "arrowSink"),
            ("dispatch_py_pyi_stub_twin", "trigger_evict", "py_stub_sink"),
        ):
            p_d, _, t_d_s, e_d = client.call_tool(
                "codaris_investigate",
                {"from": src_sym, "to": dst_sym, "budget_tokens": 1500, "format": "json"},
            )
            paths = (p_d or {}).get("paths", []) if isinstance(p_d, dict) else []
            checks[check_name] = {
                "passed": (not e_d) and len(paths) > 0,
                "paths_found": len(paths),
                "latency_ms": round(t_d_s * 1000.0, 2),
            }

        passed = sum(1 for c in checks.values() if c["passed"])
        return {
            "index_ms": index_ms,
            "cold_first_ts_query_ms": cold_ts_ms,
            "warm_repeat_ts_query_ms": warm_ts_ms,
            "after_edit_ts_query_ms": after_edit_ts_ms,
            "accuracy_passed": passed,
            "accuracy_total": len(checks),
            "checks": checks,
        }
    finally:
        client.close()


def bench_concurrency(exe: Path, repo_dir: Path, state_dir: Path) -> dict:
    env = isolated_env(state_dir)
    tasks = [
        [str(exe), "search", "compute_ledger_hash_00000"],
        [str(exe), "find-symbol", "compute_ledger_hash_00000"],
        [str(exe), "context", "where is serializeFrame defined"],
        [str(exe), "overview"],
        [str(exe), "index"],
    ]
    start = time.perf_counter()
    with concurrent.futures.ThreadPoolExecutor(max_workers=len(tasks)) as pool:
        futs = [
            pool.submit(
                subprocess.run,
                argv,
                cwd=repo_dir,
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=120,
            )
            for argv in tasks
        ]
        outcomes = []
        for argv, fut in zip(tasks, futs):
            res = fut.result()
            outcomes.append({"cmd": argv[1], "code": res.returncode, "stderr": res.stderr[:200]})
    elapsed_ms = round((time.perf_counter() - start) * 1000.0, 2)
    return {
        "wall_ms": elapsed_ms,
        "all_succeeded": all(o["code"] == 0 for o in outcomes),
        "outcomes": outcomes,
    }


def compare_reports(base_path: Path, cand_path: Path, out_path: Path | None) -> dict:
    base = json.loads(base_path.read_text(encoding="utf-8"))
    cand = json.loads(cand_path.read_text(encoding="utf-8"))

    def ratio(old: float, new: float) -> float:
        return round(old / new, 2) if new > 0 else 0.0

    indexing_cmp = {}
    for k, bv in base["cold_indexing"].items():
        cv = cand["cold_indexing"].get(k, {})
        indexing_cmp[k] = {
            "cold_ms_before": bv["cold_index_ms"],
            "cold_ms_after": cv.get("cold_index_ms"),
            "cold_speedup_x": ratio(bv["cold_index_ms"], cv.get("cold_index_ms", 0)),
            "unchanged_ms_before": bv["unchanged_reconcile_ms"],
            "unchanged_ms_after": cv.get("unchanged_reconcile_ms"),
            "unchanged_speedup_x": ratio(
                bv["unchanged_reconcile_ms"], cv.get("unchanged_reconcile_ms", 0)
            ),
        }

    mcp_cmp = {}
    for suite_key in ("warm_mcp_real_codaris", "warm_mcp_polyglot_5000"):
        b_tools = base[suite_key]["tools"]
        c_tools = cand[suite_key]["tools"]
        suite_out = {}
        for tool, bt in b_tools.items():
            ct = c_tools.get(tool, {})
            suite_out[tool] = {
                "p50_before_ms": bt["p50_ms"],
                "p50_after_ms": ct.get("p50_ms"),
                "p50_speedup_x": ratio(bt["p50_ms"], ct.get("p50_ms", 0)),
                "p95_before_ms": bt["p95_ms"],
                "p95_after_ms": ct.get("p95_ms"),
                "p95_speedup_x": ratio(bt["p95_ms"], ct.get("p95_ms", 0)),
            }
        mcp_cmp[suite_key] = suite_out

    bs = base["semantic_accuracy_and_speed"]
    cs = cand["semantic_accuracy_and_speed"]
    sem_cmp = {
        "cold_first_ts_ms_before": bs["cold_first_ts_query_ms"],
        "cold_first_ts_ms_after": cs["cold_first_ts_query_ms"],
        "cold_first_ts_speedup_x": ratio(bs["cold_first_ts_query_ms"], cs["cold_first_ts_query_ms"]),
        "after_edit_ts_ms_before": bs["after_edit_ts_query_ms"],
        "after_edit_ts_ms_after": cs["after_edit_ts_query_ms"],
        "after_edit_ts_speedup_x": ratio(bs["after_edit_ts_query_ms"], cs["after_edit_ts_query_ms"]),
        "accuracy_before": f"{bs['accuracy_passed']}/{bs['accuracy_total']}",
        "accuracy_after": f"{cs['accuracy_passed']}/{cs['accuracy_total']}",
    }

    summary = {
        "baseline_version": base.get("binary_version"),
        "candidate_version": cand.get("binary_version"),
        "cold_indexing": indexing_cmp,
        "warm_mcp": mcp_cmp,
        "semantic_accuracy_and_speed": sem_cmp,
    }
    if out_path:
        write_json(out_path, summary)
    print(json.dumps(summary, indent=2))
    return summary


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="Path to codaris release executable")
    parser.add_argument("--out", type=Path, help="Output JSON report path")
    parser.add_argument("--reps", type=int, default=12, help="Iterations per warm MCP tool")
    parser.add_argument("--compare", nargs=2, type=Path, metavar=("BASELINE", "CANDIDATE"))
    args = parser.parse_args()

    if args.compare:
        compare_reports(args.compare[0], args.compare[1], args.out)
        return 0

    if not args.binary:
        parser.error("--binary is required unless --compare is used")
    exe = args.binary.resolve(strict=True)
    ver_proc = subprocess.run([str(exe), "--version"], capture_output=True, text=True, check=True)
    binary_version = ver_proc.stdout.strip()

    with tempfile.TemporaryDirectory(prefix="codaris-prodbench-") as tmp:
        work_root = Path(tmp)
        cold_results, polyglot_repos = bench_cold_indexing(exe, work_root)
        repo_5k, state_5k = polyglot_repos[5000]
        mcp_real = bench_warm_mcp(
            exe, REPO, work_root / "state-real-codaris", "real_codaris_repo", reps=args.reps
        )
        mcp_5k = bench_warm_mcp(exe, repo_5k, state_5k, "polyglot_5000", reps=args.reps)
        semantic = bench_semantic_accuracy_and_speed(exe, work_root)
        concurrency = bench_concurrency(exe, repo_5k, state_5k)

    report = {
        "binary_version": binary_version,
        "binary_sha256": sha256_file(exe),
        "environment": environment(),
        "cold_indexing": cold_results,
        "warm_mcp_real_codaris": mcp_real,
        "warm_mcp_polyglot_5000": mcp_5k,
        "semantic_accuracy_and_speed": semantic,
        "concurrency": concurrency,
    }
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        write_json(args.out, report)
    print(json.dumps({
        "binary_version": binary_version,
        "cold_indexing": {k: {kk: vv for kk, vv in v.items() if kk != "languages"} for k, v in cold_results.items()},
        "warm_mcp_polyglot_5000_p50": {k: v["p50_ms"] for k, v in mcp_5k["tools"].items()},
        "semantic": {
            "cold_first_ts_ms": semantic["cold_first_ts_query_ms"],
            "after_edit_ts_ms": semantic["after_edit_ts_query_ms"],
            "accuracy": f"{semantic['accuracy_passed']}/{semantic['accuracy_total']}",
        },
        "concurrency": concurrency["all_succeeded"],
    }, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
