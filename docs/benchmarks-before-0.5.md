# Independent Competitor Benchmarks (`v0.3.0` → `v0.4.0`)

Living, reproducible, zero-author-bias comparison of **Codaris** against **10 real installed open-source competitors** across **6 pinned independent public repositories** (`7,989` tracked files) and **7 engineering dimensions**.

Every number and SVG chart on this page is generated directly from committed raw JSON artifacts under [`validation/results/20261229-independent-competitors/`](../validation/results/20261229-independent-competitors/) (including the frozen [`baseline-v0.3.0/`](../validation/results/20261229-independent-competitors/baseline-v0.3.0/) snapshot and the upgraded `v0.4.0` run) using independent ground-truth oracles (180 real git commits, TypeScript Compiler API `7.1.2`, Pyright `1.1.414`, and tree-sitter-rust AST). **Every win, tie, tradeoff, and remaining loss is reported without spin.**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-independent-accuracy-dark.svg">
  <img src="assets/benchmark-independent-accuracy-light.svg" width="100%" alt="Independent accuracy benchmarks comparing Codaris v0.3.0 and v0.4.0 against Semble 0.9.2, Repowise 0.66.0, Graphify 0.9.137, codebase-memory-mcp 0.13.0, Universal Ctags 6.2.1, ripgrep 16.0.0, ast-grep 0.44.1, and head-1 control.">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-independent-speed-dark.svg">
  <img src="assets/benchmark-independent-speed-light.svg" width="100%" alt="Independent speed and latency benchmarks comparing Codaris v0.3.0 and v0.4.0 against Semble 0.9.2, ripgrep 16.0.0, git grep 2.51.2, Universal Ctags 6.2.1, ast-grep 0.44.1, and codebase-memory-mcp 0.13.0.">
</picture>

---

## Test Environment, Corpora & Fairness Disclosures

- **Host:** Native Windows x64 (`x86_64-pc-windows-msvc`, `+crt-static`), isolated per-suite state directories, untouched pinned git worktrees.
- **Evaluated Codaris builds:** `Codaris v0.3.0` (baseline) vs. `Codaris v0.4.0` (`23.7 MB` native binary), both running **purely lexical** (0 MB embedding model loaded, zero LLM calls, zero cloud upload).
- **Real installed competitors:**
  - `ripgrep 16.0.0` (`BurntSushi/ripgrep` MSVC release)
  - `git grep 2.51.2` (Git for Windows)
  - `Universal Ctags 6.2.1`
  - `ast-grep 0.44.1` (`sg`)
  - `Semble 0.9.2` (`MinishLab/semble`, default hybrid **dense `model2vec` + sparse**)
  - `codebase-memory-mcp 0.13.0` (`DeusData/codebase-memory-mcp` Windows amd64 release)
  - `Repowise 0.66.0` (Python AST + `tsconfig` call-graph engine)
  - `Graphify 0.9.137` (code-only AST + community graph, no LLM)
  - `Repomix 1.19.0` (whole-repo default & `--compress` AI context packer)
- **Independent Oracles:** **TypeScript `7.1.2`** Compiler API (`zod`, `hono`, `xstate`), **Pyright `1.1.414`** (`requests`, `fastapi`), **tree-sitter-rust** AST (`ripgrep`), and **180 real git commits** (0 explicit filenames in query text).
- **Fairness disclosures:**
  - `Semble 0.9.2` runs its default neural `model2vec` dense+sparse embeddings; `Codaris` ran lexical-only (0 MB model). Semble required a documented `pathspec>=1.0` shim in the shared Python venv (`repowise` pins `pathspec<1`).
  - `codebase-memory-mcp 0.13.0` ran cleanly via in-process MCP (`persistence=false`) in the retrieval, semantic, and context suites, while failing to create its Windows daemon endpoint in the standalone cold-CLI speed harness (recorded cleanly as `ERR`).

| Independent Corpus | Language | Pinned Commit | Tracked Files | Primary Stress Angle |
| :--- | :--- | :--- | ---: | :--- |
| `psf/requests` | Python | `c184a0aa73` | 130 | Small-medium Python HTTP library |
| `BurntSushi/ripgrep` | Rust | `496a9db8af` | 231 | Rust workspace (tests Codaris without typed binder) |
| `honojs/hono` | TypeScript | `e5918fd32b` | 561 | Modern TS framework with `index.ts` barrel modules |
| `colinhacks/zod` | TypeScript | `43ef1883df` | 752 | Generic-heavy TypeScript library |
| `statelyai/xstate` | TypeScript | `3cd947618f` | 2,997 | Large TS monorepo (semantic tail-latency & multi-hop stress) |
| `fastapi/fastapi` | Python | `3c09ba28f6` | 3,318 | Large Python framework + extensive translated docs |

---

## Executive Scorecard (`v0.3.0` → `v0.4.0` vs. Best Competitor)

| Dimension | Verdict (`v0.4.0`) | Codaris `v0.3.0` | Codaris `v0.4.0` | Best Competitor | Objective Assessment |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Static Call-Graph F1 (TS/Py, 200 targets)** | **Clear Win** | 97.2% F1 | **98.2% F1** (`98.1% P / 98.3% R`) | Repowise `88.2%` | **+10.0 pp** over #2; `100%` on `fastapi`, `99.0%` on `xstate`, `98.9%` on `hono`, `94.1%` on `zod` (`+4.4 pp`). |
| **Multi-Hop Path Tracing (125 2–4-hop chains)** | **Clear Win** | 94.4% / 95.2% | **97.6% / 97.6%** (`122/125`, **0/125** false comp) | Repowise `91.2%`, CBM `88.0%` | `xstate` jumped **`80/84% → 96.0%`** (tied #1 with CBM); **+6.4 pp** pooled over #2 with `0.0%` false completeness. |
| **No-Filename Bug Localization (180 commits)** | **Lead (Full) / Edge (Short)** | 63.3% H@1 / 0.721 MRR (`ctx`) | **68.3% H@1 / 0.761 MRR** (lexical!) | Semble `62.2% / 0.717` (neural) | Crushes `rg_bm25`/`ctags`/`CBM` (`+0.25 to +0.34` MRR, `p>0=1.0`). Leads neural Semble `+6.1 pp` H@1 / `+4.5 pp` MRR (`p>0=0.968`) on full reports; `#1` on all short-query metrics too (95% CI still barely crosses 0). |
| **Warm Full-Text & Symbol Search (90 symbols)** | **Clear Win** | `13.16 ms` search / `0.61 ms` sym | **`4.38 ms` search / `0.48 ms` sym** | Semble `6.03 ms`; `ctags` `0.21 ms` | Warm `codaris_search` **3.0× faster** (beats Semble pooled and on 5/6 repos); p99 `48.8 → 13.95 ms`; `15–58 MB` RSS vs Semble `160–209 MB`. |
| **1-File Incremental Edit Sync (`zod`/`xstate`/`fastapi`)** | **Clear Win** | `29.9–50.7 ms` | **`32.4–44.2 ms`** | `rg` `48–107 ms`; Semble `298–879 ms` | Beats even stateless `ripgrep` & `git grep` on all 3 repos; **7×–180×** faster than indexed rivals. |
| **Token-Budget Hunk Recall & Precision (500–2k tok)** | **Win (500–2k) / Tradeoff (4k)** | `0.211` HunkR / `0.116` tfPrec @ 2k | **`0.261` HunkR / `0.550` tfPrec @ 2k** | Semble `0.253` HunkR; CBM `0.085` hPrec | Beats `Semble` on Hunk Recall at 500, 1k, and 2k tokens, beats `head-1` on single-file commits (`0.289 vs 0.210`), and boosts target-file precision **4.7×**. **Honest tradeoff:** File Recall dipped (`0.835 → 0.602` @ 2k) and 4k Hunk Recall (`0.332`) trails Semble (`0.373`). |
| **Staleness & Live-Disk Integrity** | **Clear Win** | **0/2** deleted, **0/2** stale | **0/2** deleted, **0/2** stale | All 4 other indexed rivals failed | Only indexed tool returning exact live lines after mutation without manual re-index. |
| **Semantic p95 vs. Single-Query p99 Outliers** | **Improved p95 / Loss p99** | `534 ms` p95 / `1,987 ms` p99 | **`95.8 ms` p95** / `1,916 ms` p99 | Repowise `0.4 ms`; CBM `31.0 ms` | Max repo p95 cut **5.57×** (`xstate` `534 → 96 ms`, `fastapi` `60 → 22.5 ms`), `trace_path` outliers eliminated — but 2 ultra-common `trace(callers)` targets still spike (`3,848 ms` `xstate`, `1,136 ms` `fastapi`). |
| **Cold CLI Search & Large Docs Indexing** | **Improved / Still Behind** | `635 ms` CLI p95; `5.97 s` `fastapi` | **`179 ms` CLI p95**; **`3.95 s`** `fastapi` | `rg` `45 ms` p50; `ctags` `2.19 s / 9.3 MB` | Cold CLI p95 cut **3.55×** (beats `git grep` p99 `203 ms`), `fastapi` cold index **1.51× faster** — but cold CLI p50 (`139 ms`) still trails stateless `rg` (`45 ms`), and `fastapi` disk (`49 MB`) trails `ctags`/`Semble`. |
| **Rust / Non-Typed Call Graphs** | **Loss (Unchanged)** | `0%` (`trace`); `45.9%` wrong-type FPs (`ctx`) | `0%` (`trace`); `45.9%` wrong-type FPs (`ctx`) | Repowise `78.1%` R / **0%** wrong-type FPs | `codaris_trace` remains TS/JS/Python-only; Rust stays on heuristic `codaris_context` or imported SCIP. |
| **Architecture File-Level Cycles** | **Partial Gain / Narrow Scope** | `0` cycles across 4 repos | `1` cycle (`requests`), `74–719` `file_edges` | CBM / Repowise export full file graphs | Native O(V+E) Tarjan SCC now catches runtime intra-component cycles (`requests`) at `8×–60×` faster speed & `242–1,468` tokens, while deliberately excluding `import type` cycles (`zod`/`hono`). |

---

## 1. Speed, Indexing, Incremental Updates & Resource Footprint

Source: [`bench_indep_speed.py`](../validation/harness/bench_indep_speed.py) → [`baseline-v0.3.0/speed_resources.json`](../validation/results/20261229-independent-competitors/baseline-v0.3.0/speed_resources.json) vs. [`speed_resources.json`](../validation/results/20261229-independent-competitors/speed_resources.json)

### Pooled Query Latency (90 deterministically mined symbols = 15/repo × 6 repos)

| Tool | `v0.3.0` p50 / p95 / p99 | `v0.4.0` p50 / p95 / p99 | Speedup (`v0.3 → v0.4`) | Hits | Warm RSS |
| :--- | ---: | ---: | :---: | ---: | ---: |
| `ctags_lookup` (static on-disk bsearch) | 0.31 / 0.40 / 0.46 ms | **0.21 / 0.36 / 0.39 ms** | — | 90/90 | n/a |
| **`codaris_mcp_find_symbol`** *(warm MCP)* | 0.61 / 1.23 / 3.95 ms | **0.48 / 0.79 / 1.46 ms** | **1.3× p50 / 2.7× p99** | 90/90 | 15–58 MB |
| **`codaris_mcp_search`** *(warm MCP)* | 13.16 / 33.31 / 48.76 ms | **4.38 / 12.84 / 13.95 ms** | **3.0× p50 / 3.5× p99** | 90/90 | 15–58 MB |
| `semble_warm` *(in-process)* | 7.12 / 10.95 / 12.59 ms | 6.03 / 10.88 / 12.44 ms | — | 90/90 | 160–209 MB |
| **`codaris_mcp_rank`** *(warm MCP)* | 10.30 / 19.61 / 22.35 ms | **8.00 / 16.84 / 18.23 ms** | **1.3× p50 / 1.2× p99** | 90/90 | 16–64 MB |
| **`codaris_mcp_context`** *(warm MCP)* | 12.70 / 244.24 / 342.26 ms | **8.84 / 207.78 / 310.18 ms** | **1.4× p50** | 90/90 | 28–94 MB |
| `ripgrep 16.0.0` *(cold CLI)* | 49.62 / 182.96 / 215.99 ms | 45.28 / 104.74 / 133.49 ms | — | 89/90 | 9–18 MB |
| `git grep 2.51.2` *(cold CLI)* | 73.73 / 233.76 / 248.94 ms | 65.32 / 169.91 / 203.31 ms | — | 89/90 | 8 MB |
| **`codaris_cli_search`** *(cold CLI)* | 153.62 / 635.43 / 665.33 ms | **139.08 / 178.78 / 185.65 ms** | **3.55× p95 / 3.58× p99** | 90/90 | 13–25 MB |
| `ast-grep 0.44.1` *(cold CLI)* | 402.33 / 1,457 / 1,558 ms | 378.31 / 1,280 / 1,426 ms | — | 76/90 | — |

### Cold Indexing Time (ms), Disk Footprint (MB) & Peak RSS (`v0.4.0` vs. Competitors)

| Repo (Files) | Codaris `v0.3.0` → `v0.4.0` | Universal Ctags | Semble 0.9.2 | Repowise 0.66.0 | Graphify 0.9.137 |
| :--- | :--- | ---: | ---: | ---: | ---: |
| **`requests` (130)** | 225 → 282 ms (1.8 MB / 17 MB RSS) | **193 ms / 0.2 MB** | 883 ms / 2.3 MB / 188 MB | 1,136 ms / 92 MB | 2,423 ms / 1.3 MB |
| **`ripgrep` (231)** | 717 → **531 ms** (7.7 MB / 34 MB RSS) | **109 ms / 0.5 MB** | 1,204 ms / 10.3 MB / 203 MB | 4,561 ms / 146 MB | 3,443 ms / 4.0 MB |
| **`hono` (561)** | 1,014 → **835 ms** (8.8 MB / 38 MB RSS) | **631 ms / 1.0 MB** | 1,644 ms / 16.0 MB / 231 MB | 8,351 ms / 142 MB | 7,516 ms / 3.6 MB |
| **`zod` (752)** | 1,101 → 1,407 ms (16.7 MB / 60 MB RSS) | **765 ms / 1.9 MB** | 1,821 ms / 19.2 MB / 247 MB | 11,131 ms / 208 MB | 9,160 ms / 5.1 MB |
| **`xstate` (2,997)** | **2,935 → 2,972 ms** (29.6 MB / 76 MB RSS) | 3,867 ms / **4.1 MB** | 3,316 ms / 45.3 MB / 362 MB | 25,811 ms / 299 MB | 26,243 ms / 17.9 MB |
| **`fastapi` (3,318)** | 5,974 → **3,949 ms** (**1.51×**; 49.0 MB / 110 MB) | **2,188 ms / 9.3 MB** | 2,258 ms / 24.1 MB / 255 MB | 13,405 ms / 178 MB | 14,458 ms / 12.3 MB |

### Incremental Single-File Edit Latency (`v0.4.0` vs. Competitors)

| Tool | `zod` (752) | `xstate` (2,997) | `fastapi` (3,318) |
| :--- | ---: | ---: | ---: |
| **`codaris_mcp_warm`** *(auto-detect, attempt #1)* | **44.0 ms** | **44.2 ms** | **32.4 ms** |
| `ripgrep 16.0.0` *(stateless `rg -n -w`)* | 48.0 ms | 81.3 ms | 106.6 ms |
| `git grep 2.51.2` *(stateless)* | 75.0 ms | 148.0 ms | 158.4 ms |
| `codaris refresh <path>` *(CLI)* | 145.2 ms | 191.1 ms | 147.3 ms |
| `codaris index` *(CLI incremental)* | 176.8 ms | 199.4 ms | 188.2 ms |
| `semble 0.9.2` *(incremental `from_path` + save)* | 298.3 ms | 878.7 ms | 644.4 ms |
| `ctags -R` *(full re-tag)* | 1,071.6 ms | 5,015.4 ms | 5,853.2 ms |

---

## 2. Independent Zero-Bias Retrieval & Bug-Fix Localization (180 Real Commits)

Source: [`bench_indep_retrieval.py`](../validation/harness/bench_indep_retrieval.py) → [`baseline-v0.3.0/retrieval_localization.json`](../validation/results/20261229-independent-competitors/baseline-v0.3.0/retrieval_localization.json) vs. [`retrieval_localization.json`](../validation/results/20261229-independent-competitors/retrieval_localization.json)

Mined **180 real non-merge commits** (30/repo, 144 bug fixes + 36 feature/refactor commits, **0/180** containing explicit filenames in the first 480 chars).

| Suite | System | Hit@1 | Hit@5 | Hit@10 | MRR@10 | NDCG@10 | p50 ms | p95 ms |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Short Subject** *(no scope/prefix)* | **`codaris_context` `v0.4.0`** *(lexical)* | **0.567** *(0.550)* | **0.833** | **0.878** | **0.674** *(0.664)* | **0.701** *(0.695)* | 20.0 | **46.2** |
| | **`codaris_rank` `v0.4.0`** *(lexical)* | **0.567** *(0.550)* | 0.828 | **0.878** | **0.674** *(0.664)* | 0.701 *(0.694)* | 24.5 | **43.3** |
| | `semble 0.9.2` *(hybrid neural)* | 0.561 | 0.811 | 0.839 | 0.662 | 0.680 | **12.9** | 51.4 |
| | `ripgrep_bm25` | 0.272 | 0.628 | 0.711 | 0.421 | 0.465 | 357.3 | 828.3 |
| | `ctags_symbol_rank` | 0.294 | 0.572 | 0.622 | 0.406 | 0.418 | 0.1 | 1.0 |
| | `codebase_memory_mcp` *(BM25)* | 0.222 | 0.483 | 0.600 | 0.329 | 0.358 | 32.6 | 91.8 |
| **Full Report** *(subject+body ≤480c)* | **`codaris_context` `v0.4.0`** *(lexical)* | **0.683** *(0.633)* | **0.856** | **0.911** | **0.761** *(0.721)* | **0.771** *(0.734)* | 22.1 | 113.0 *(284.5)* |
| | **`codaris_rank` `v0.4.0`** *(lexical)* | **0.683** *(0.650)* | **0.856** | 0.906 | **0.761** *(0.739)* | 0.769 *(0.754)* | 26.7 | **63.6** |
| | `semble 0.9.2` *(hybrid neural)* | 0.622 | **0.856** | 0.889 | 0.717 | 0.737 | **14.5** | 101.5 |
| | `ctags_symbol_rank` | 0.406 | 0.672 | 0.711 | 0.510 | 0.517 | 0.1 | 1.7 |
| | `ripgrep_bm25` | 0.317 | 0.639 | 0.761 | 0.454 | 0.503 | 475.1 | 1,073.3 |
| | `codebase_memory_mcp` *(BM25)* | 0.294 | 0.606 | 0.733 | 0.421 | 0.457 | 60.6 | 157.9 |

*(Parentheses show frozen `v0.3.0` baseline values.)*

- **Paired Bootstrap 95% CIs (`v0.4.0` `codaris_context` vs. neural `Semble 0.9.2`, 1,000 resamples):**
  - **Full reports:** Hit@1 `+6.11 pp [-1.67, +13.33]` (`p>0 = 0.938`), MRR@10 **`+4.46 pp [-0.23, +9.19]` (`p>0 = 0.968`, 41 W / 113 T / 26 L)**, NDCG@10 **`+3.46 pp [-0.29, +7.23]` (`p>0 = 0.968`)** — purely lexical Codaris leads numerically on every metric and cuts `hono` full-report MRR deficit in half (`0.791 → 0.834` vs. Semble `0.871`), while `hono` short-query MRR (`0.546` vs. `0.715`) still favors Semble's dense embeddings on pure synonym queries.
  - **Vs. `ripgrep_bm25`, `ctags`, `codebase-memory-mcp`:** `+0.25 to +0.34` MRR@10 (`p>0 = 1.000` on all 6 repos).

---

## 3. Static Call Graphs, Multi-Hop Paths & Compiler-Oracle Accuracy

Source: [`bench_indep_semantic.py`](../validation/harness/bench_indep_semantic.py) → [`baseline-v0.3.0/semantic_graphs.json`](../validation/results/20261229-independent-competitors/baseline-v0.3.0/semantic_graphs.json) vs. [`semantic_graphs.json`](../validation/results/20261229-independent-competitors/semantic_graphs.json)

### Typed Languages (`TypeScript 7.1.2` & `Pyright 1.1.414`: 5 Repos, 200 Targets, 411 GT Edges, 125 2–4-Hop Chains)

| Tool | Total Idx (s) | Caller P | Caller R | Caller F1 | Multi-Hop (125) | False Comp. | Med p50 | Max Repo p95 | Max Repo p99 | Worst Query |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **`codaris v0.4.0`** | **4.92** | **98.1%** | **98.3%** | **98.2%** *(97.2%)* | **97.6%** (`122/125`) | **0.0%** (`0/125`) | 2.01 ms | **95.8 ms** *(534.2)* | 1,916.2 ms | 3,847.6 ms |
| `codaris v0.3.0` *(baseline)* | 5.50 | 97.1% | 97.3% | 97.2% | 94.4% / 95.2% | 0.0% (`0/125`) | 3.56 ms | 534.2 ms | 1,986.8 ms | 3,704.9 ms |
| `repowise 0.66.0` | 62.92 | 94.8% | 82.5% | 88.2% | 91.2% (`114/125`) | N/A | **0.009 ms** | **0.108 ms** | **0.409 ms** | **0.761 ms** |
| `graphify 0.9.137` | 43.31 | 92.0% | 68.6% | 78.6% | 67.2% (`84/125`) | N/A | 0.009 ms | 0.157 ms | 0.379 ms | 0.505 ms |
| `codebase_memory_mcp 0.13` | 34.20 | 89.9% | 68.6% | 77.8% | 88.0% (`110/125`) | N/A | 16.15 ms | 23.98 ms | 30.97 ms | 34.99 ms |
| `ast_grep 0.44.1` | 0.00 | 36.0% | 95.4% | 52.3% | N/A | N/A | 1,046.5 ms | 1,772.5 ms | 2,290.8 ms | 2,600.5 ms |
| `ripgrep 16.0.0 -w` | 0.00 | 11.0% | 99.0% | 19.7% | N/A | N/A | 44.14 ms | 196.0 ms | 200.8 ms | 201.9 ms |

- **Per-repo `v0.3.0 → v0.4.0` breakthroughs:**
  - `xstate`: Caller F1 `97.9% → 99.0%`, Multi-Hop **`80.0/84.0% → 96.0/96.0%`** (tied #1 with CBM), p95 **`534.2 → 95.8 ms` (5.57× faster)**, `trace_path` outliers eliminated.
  - `zod`: Caller F1 **`89.7% → 94.1%` (+4.4 pp)**, Multi-Hop **`100%`**, p95 **`211.6 → 92.5 ms` (2.3× faster)**.
  - `fastapi`: Caller F1 **`100.0%`**, Multi-Hop **`100%`**, p95 **`60.0 → 22.5 ms` (faster than CBM `28.7 ms`)**.
  - `hono`: Caller F1 **`98.9%`**, Multi-Hop **`100%`**, p50 **`3.56 → 1.62 ms`**.
  - `requests`: Caller F1 **`98.3%`**, Multi-Hop `92.0%` (trails CBM `100%` / Repowise `96%`), p95 **`31.7 → 7.2 ms` (4.4× faster)**.

### Honest Non-Typed Language Evaluation: Rust (`BurntSushi/ripgrep`, 25 Targets)

| Tool | Idx (s) | Unique-15 P / R / F1 | Overloaded-10 Same-Type R | Provably Wrong-Type Callers | p50 / p99 (ms) |
| :--- | ---: | :---: | ---: | ---: | ---: |
| **`codaris_trace`** | 0.66 | **0.0% / 0.0% / 0.0%** *(TS/JS/Py only)* | **0.0%** | 0/0 | 0.34 / 54.8 |
| **`codaris_context`** *(fallback)* | 0.66 | 87.5% / 87.5% / 87.5% | 78.1% (25/32) | **45.9% (112/244)** | 14.5 / 169.7 |
| `codebase_memory_mcp` | 6.61 | 83.6% / 82.1% / 82.9% | 65.6% (21/32) | **0.0% (0/38)** | 18.3 / 25.4 |
| `repowise` | 4.74 | 82.6% / 67.9% / 74.5% | **78.1%** (25/32) | **0.0% (0/43)** | 0.015 / 0.042 |
| `graphify` | 2.33 | 72.0% / 32.1% / 44.4% | 75.0% (24/32) | **0.0% (0/28)** | 0.014 / 0.066 |

---

## 4. AI Context-Budget Efficiency, Architecture & Staleness Safety

Source: [`bench_indep_context_arch.py`](../validation/harness/bench_indep_context_arch.py) → [`baseline-v0.3.0/context_architecture.json`](../validation/results/20261229-independent-competitors/baseline-v0.3.0/context_architecture.json) vs. [`context_architecture.json`](../validation/results/20261229-independent-competitors/context_architecture.json)

### Token-Budgeted Retrieval (75 Real Commits × 4 Budgets, ±5-Line Hunk Tolerance, 100% Budget Compliance)

| Budget | Tool | File Recall | Hunk Recall | Line Recall | Target-File Prec | Hunk Line Prec |
| ---: | :--- | ---: | ---: | ---: | ---: | ---: |
| **500** | **`codaris_context` `v0.4.0`** | 0.473 *(0.635)* | **0.150** *(0.142)* | 0.110 | **0.500** *(0.325)* | **0.157** *(0.104)* |
| | `semble_chunks 0.9.2` | **0.487** | 0.146 | 0.112 | 0.299 | 0.094 |
| | `codebase_memory_mcp` | 0.392 | 0.131 | **0.118** | 0.343 | 0.124 |
| **1,000** | **`codaris_context` `v0.4.0`** | 0.497 *(0.754)* | **0.223** *(0.173)* | **0.182** *(0.132)* | **0.557** *(0.191)* | **0.136** *(0.064)* |
| | `semble_chunks 0.9.2` | **0.570** | 0.191 | 0.152 | 0.193 | 0.056 |
| | `codebase_memory_mcp` | 0.470 | 0.160 | 0.135 | 0.333 | 0.097 |
| **2,000** | **`codaris_context` `v0.4.0`** | 0.602 *(0.835)* | **0.261** *(0.211)* | **0.214** *(0.170)* | **0.550** *(0.116)* | **0.085** *(0.036)* |
| | `semble_chunks 0.9.2` | **0.724** | 0.253 | **0.214** | 0.139 | 0.045 |
| | `codebase_memory_mcp` | 0.525 | 0.192 | 0.162 | 0.311 | **0.085** |
| **4,000** | **`codaris_context` `v0.4.0`** | 0.686 *(0.865)* | 0.332 *(0.347)* | 0.254 *(0.318)* | **0.535** *(0.430)* | 0.061 *(0.072)* |
| | `semble_chunks 0.9.2` | **0.848** | **0.373** | **0.326** | 0.106 | 0.035 |
| | `codebase_memory_mcp` | 0.532 | 0.195 | 0.163 | 0.308 | **0.082** |

- **Single-file commits @ 2,000 tokens (n = 19):** `codaris_context v0.4.0` now beats **both** `head-1` and `Semble` across Hunk Recall (`0.289` vs. `head-1` `0.210` / `Semble` `0.263`), Line Recall (`0.309` vs. `0.210` / `0.283`), and Hunk Precision (`0.033` vs. `0.018` / `0.017`), while raising Target-File Precision `4.7×` (`0.075 → 0.350`).

### Whole-Repo Packing (`Repomix 1.19.0`) vs. Targeted Codaris Bundle

- Codaris (`overview` + `architecture` + `context(2000)`) stays flat at **`2.3k–4.2k` tokens** across all 6 repos — **`151×–1,680×` smaller than Repomix default** (`346k–6.34M` tokens) and **`52×–1,406×` smaller than Repomix `--compress`**.
- **When Repomix wins:** On small-to-medium repos (`requests` 315k, `hono` 189k, `ripgrep` 505k, `zod` 736k compressed), whole-repo packing fits inside a single 200k–1M prompt window with 100% recall and zero retrieval miss risk.

### Architecture Cycles & Live-Disk Staleness Safety

- **File-level Tarjan SCC cycles (`v0.4.0`):** `codaris_architecture` now exposes `file_edges` (`74` `requests`, `719` `zod`, `603` `hono`, `162` `ripgrep`) and live-verified `file_cycles` (detecting `requests`'s runtime intra-component cycle in `242` tokens / `26 ms`, while deliberately excluding `import type`-only cycles in `zod`/`hono`).
- **Staleness & Integrity Audit (live disk mutation without manual re-index):** **`Codaris v0.4.0` remains the ONLY indexed tool with `0/2` deleted symbols and `0/2` stale line numbers** (native watcher + BLAKE3). `Semble` (warm mem), `codebase-memory-mcp`, `Universal Ctags`, and `Graphify` all returned stale lines or deleted symbols.

### Rust and Go after `v0.4.0`: `codaris_trace` binds calls (Linux, 8 repositories)

`v0.4.0` answered none of these questions (F1 `0.000`). Truth: every name in call position, resolved by rust-analyzer or gopls. 160 caller, 80 callee and
60 path questions on `clap`, `fd`, `cobra` and `gin`, whose questions and errors were not looked at while the resolver was written. The last column is the
development set (`ripgrep`, `bat`, `mux`, `urfave/cli`): its misses were read and fixed, so it is no evidence of accuracy elsewhere.

| Tool | Callers P / R / F1 | Rust F1 | Go F1 | Callees F1 | Valid paths | Development F1 |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: |
| **`codaris trace`, this change** | 1.000 / 0.914 / 0.955 | 0.913 | 0.994 | 0.953 | 54/60 | 1.000 |
| `codegraph` 1.6.7 | 0.962 / 0.937 / 0.949 | 0.899 | 0.998 | 0.978 | 54/60 | 0.950 |
| `repowise` 0.66.0 | 0.999 / 0.900 / 0.947 | 0.935 | 0.957 | 0.939 | 51/60 | 0.914 |
| `codebase-memory-mcp` 0.13.0 | 0.961 / 0.843 / 0.898 | 0.810 | 0.978 | 0.844 | 46/60 | 0.864 |
| `graphify` 0.9.137 | 0.964 / 0.638 / 0.768 | 0.694 | 0.836 | 0.724 | 30/60 | 0.659 |
| `ast-grep` 0.51.4, by name | 0.246 / 0.952 / 0.391 | 0.317 | 0.493 | 0.328 | 45/60 | 0.198 |

Against the best other tool, with paired 95% intervals: callers `+0.006` [-0.0222, 0.0471] (a tie), callees
`-0.025` [-0.0551, -0.0019] (**a loss** to `codegraph`), paths `+0.000` [-0.0833, 0.0667] (a tie). On Rust alone callers
**lose** to `repowise` (`-0.023`): calls on receivers whose type is not found out stay `unresolved`. Dispatch through traits and interfaces, functions handed over as
values and code under inactive `cfg` were not judged. `codaris_context` still matches Rust and Go callers by name (F1 `0.536` here).
Harness: `validation/harness/bench_linux_systems_callgraph.py`; results: `validation/results/20261229-linux-independent/`.

### Java, C#, C and C++, and 351 real issues (`0.5.0`, Linux)

Call by call against javac, Roslyn and clang on 15 open projects, `codaris_trace` reaches F1 98.9–99.8 (Java), 96.8–98.4 (C#), 98.9–99.4 (C) and 92.2–98.7 (C++); before, it
answered none. As a first look, on projects whose errors nobody had read: jackson-core 97.6, redis 98.9, jq 99.4, cpp-httplib 98.7, but nlohmann/json 41.3 and Catch2 78.1.
On 351 issues of 24 projects `codaris locate` names a file of the fix first in 67.2% (63.2% before; BM25 36.8%).
Everything, losses too: [20261230-open-projects](../validation/results/20261230-open-projects/NOTE.md).

### PHP, Kotlin and Ruby (Linux)

Call by call on 19 open projects, against PHPStan, the Kotlin compiler and Ruby's own `TracePoint` while the projects' tests run: F1 98.8–99.9 (PHP), 96.7–99.5 (Kotlin)
and 83.0–97.3 (Ruby). As a first look, before any miss was read: PHP 97.7–100, Kotlin 85.2–98.5, Ruby 77.7–93.8. Ruby is judged only where tests run, and
code that Ruby writes as text is not followed. Table, dropped ideas and limits: [20261230-language-engines](../validation/results/20261230-language-engines/NOTE.md).

---

### Historical follow-up: Rust macro inference and Linux commit retrieval

The separate resolver branch [`074a3dc`](https://github.com/brutalstein/codaris/commit/074a3dcd85843dd0c70341d8c25b27b5be209d8a) reports Rust/Go trace caller F1 0.956, Rust-only F1 0.914, Go-only F1 0.994, callee F1 0.976 and 54/60 valid paths on four evaluation repositories. The earlier raw trace result is retained separately. The follow-up scored the same held-out repositories multiple times, and the recorded executable version does not establish a cryptographic source-to-binary link. These figures are historical branch observations, not results for the consolidated candidate; the full independent reproduction remains outstanding.

A separate v0.4.0 Linux commit-retrieval campaign reports 799 historical commits (396 evaluation commits) and MRR@10 0.709 versus 0.591 for Repowise on the evaluation subset. It is not a benchmark of the new resolver or combined engine. Semble was unavailable. See [raw follow-up trace results](../validation/results/20261229-linux-independent/systems_callgraph-rust-go-macros.json), [retrieval results](../validation/results/20261229-linux-independent/retrieval-v0.4.0.json), and the [follow-up note](../validation/results/20261229-linux-independent/NOTE-rust-macro-followup.md). Preserve the original result files and their limitations.

## Remaining Honest Weak Spots (Next Benchmark Cycle Targets)

1. **Single-query `codaris_trace(callers)` p99 spikes on ultra-high-fan-in methods** (`xstate` `types.ts:2631` `3,848 ms`; `fastapi` `routing.py:3178` `1,136 ms`) vs. pre-materialized graph stores (`Repowise` `0.4 ms`, `codebase-memory-mcp` `31 ms`).
2. **Typed call-graph coverage beyond TS/JS/Python** and, since the change above, Rust/Go and Java, Kotlin, C#, C, C++, PHP and Ruby (0.5.0): other languages rely on heuristic `codaris_context` or imported SCIP snapshots.
3. **Cold CLI `codaris search` p50 (`139 ms`) & `fastapi` disk size (`49 MB`)** vs. stateless `ripgrep` (`45 ms`, `0 MB`) and `ctags` (`9.3 MB`).
4. **4,000-token `codaris_context` File/Hunk Recall tradeoff** (`0.686 / 0.332` vs. `Semble` `0.848 / 0.373`) — future work can append compact file-path/symbol headers for secondary candidates without sacrificing the `500–2,000`-token hunk-precision breakthrough.
