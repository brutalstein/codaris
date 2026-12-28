# Production Benchmarks (v0.2.0 vs. v0.3.0 — Native Windows x64)

- **Date:** 2026-12-28
- **Harness:** `validation/harness/production_bench.py` (100% offline, deterministic, zero LLM calls)
- **Host:** Native Windows x64, 32 logical processors, 31.2 GiB RAM, NVMe, MSVC `+crt-static` release builds
- **Binaries compared back-to-back:**
  - Baseline: `codaris 0.2.0` (`baseline-v0.2.0.json`)
  - Candidate: `codaris 0.3.0` (`candidate-v0.3.0.json`)
  - Diff summary: `comparison-v0.2.0-vs-v0.3.0.json`

## Key Measured Results

### 1. Parallel Cold Indexing (`std::thread::scope` + single-tx summary write + WAL tuning)

| Corpus | v0.2.0 Cold | v0.3.0 Cold | Speedup | v0.3.0 Throughput |
| :--- | ---: | ---: | ---: | ---: |
| Real `codaris` repo (1,139 files) | 2,496.8 ms | 1,392.9 ms | **1.79x** | 817.7 files/s |
| Polyglot 1,000 files | 1,703.5 ms | 976.4 ms | **1.74x** | 1,024.2 files/s |
| Polyglot 5,000 files | 7,826.7 ms | 4,564.4 ms | **1.71x** | 1,095.4 files/s |
| Polyglot 10,000 files | 15,762.1 ms | 10,766.5 ms | **1.46x** | 928.8 files/s |

*Honest tradeoff:* 32 MiB SQLite page cache (`PRAGMA cache_size=-32768`) raised 10k-file cold-index peak RSS from `32.4 MB` to `49.7 MB`.

### 2. Warm MCP Server Latency (5,000-file polyglot repo, 12 iterations per tool)

| MCP Tool | v0.2.0 p50 | v0.3.0 p50 | Speedup | v0.3.0 p95 |
| :--- | ---: | ---: | ---: | ---: |
| `codaris_refresh_semantic` | 267.31 ms | **1.66 ms** | **161.0x** | 1.83 ms |
| `codaris_graph_symbol` | 250.45 ms | **1.82 ms** | **137.6x** | 1.95 ms |
| `codaris_architecture` (overview) | 55.48 ms | **0.75 ms** | **74.0x** | 0.91 ms |
| `codaris_overview` | 261.78 ms | **4.55 ms** | **57.5x** | 4.62 ms |
| `codaris_benchmark` | 261.75 ms | **10.17 ms** | **25.7x** | 10.52 ms |
| `codaris_rank` | 260.79 ms | **11.92 ms** | **21.9x** | 12.07 ms |
| `codaris_blast_radius` | 291.71 ms | **23.49 ms** | **12.4x** | 23.93 ms |
| `codaris_impact` | 286.18 ms | **23.68 ms** | **12.1x** | 24.52 ms |
| `codaris_architecture` (word Q) | 80.58 ms | **14.80 ms** | **5.44x** | 15.28 ms |
| `codaris_find_symbol` | 1.27 ms | **0.47 ms** | **2.70x** | 0.50 ms |
| `codaris_symbols` | 1.37 ms | **0.62 ms** | **2.21x** | 0.89 ms |
| `codaris_investigate` (word Q) | 85.16 ms | **69.82 ms** | **1.22x** | 73.20 ms |

### 3. Semantic Engine Speed & Targeted Accuracy Suite (400-file TS/JS/Python repo)

- **Cold first TS query (ambient scan):** `89.95 ms` -> **`39.62 ms`** (**2.27x faster**)
- **Post-edit TS query (after 1-file edit):** `71.32 ms` -> **`22.81 ms`** (**3.13x faster**)
- **Targeted accuracy & completeness checks:** `4/11` -> **`11/11` (100%)**
- **Concurrent 4-reader + 1-writer stress (5,000 files):** PASS (`0` errors)

## Scope & Limits

These synthetic polyglot and targeted semantic suites provide controlled, apples-to-apples, reproducible latency and regression measurements on native Windows. They do not replace re-running the pinned external multi-repository accuracy evaluations (`validation/results/20261225-*`, `20261226-*`) on large third-party corpora.
