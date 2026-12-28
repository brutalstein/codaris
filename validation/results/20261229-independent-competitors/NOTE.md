# Independent Multi-Competitor Benchmark Suite — 2026-12-29 (Codaris v0.3.0 Baseline)

Zero-author-bias, head-to-head evaluation of **Codaris v0.3.0** (`C:\Tools\Codaris\codaris.exe`, MSVC `+crt-static`, purely lexical — zero dense embedding model loaded) against **10 real installed open-source competitors** on **6 pinned independent public repositories** (`7,989` tracked files total) on native Windows x64.

## Pinned Independent Corpora

| Repo | Language | Pinned Commit SHA | Tracked Files | Role in Suite |
| :--- | :--- | :--- | ---: | :--- |
| `psf/requests` | Python | `c184a0aa73` | 130 | Small-medium Python HTTP library |
| `BurntSushi/ripgrep` | Rust | `496a9db8af` | 231 | Rust workspace (tests Codaris without typed binder) |
| `honojs/hono` | TypeScript | `e5918fd32b` | 561 | Modern TS framework with `index.ts` barrels |
| `colinhacks/zod` | TypeScript | `43ef1883df` | 752 | Generic-heavy TypeScript library |
| `statelyai/xstate` | TypeScript | `3cd947618f` | 2,997 | Large TS monorepo (known p99 tail-latency stress test) |
| `fastapi/fastapi` | Python | `3c09ba28f6` | 3,318 | Large Python framework + extensive translated docs |

## Installed Competitors & Independent Oracles

- **Codaris `0.3.0`** (CLI + persistent warm MCP stdio server, lexical only)
- **ripgrep `16.0.0`** (`BurntSushi/ripgrep` MSVC release)
- **git grep `2.51.2`** (Git for Windows)
- **Universal Ctags `6.2.1`**
- **ast-grep (`sg`) `0.44.1`**
- **Semble `0.9.2`** (`MinishLab/semble`, default hybrid `model2vec` dense+sparse; isolated `pathspec>=1.0` shim noted in JSON due to `repowise` pinning `pathspec<1` in shared venv)
- **codebase-memory-mcp `0.13.0`** (`DeusData/codebase-memory-mcp` Windows amd64 release)
- **Repowise `0.66.0`** (Python AST + tsconfig call graph)
- **Graphify `0.9.137`** (code-only AST graph, no LLM)
- **Repomix `1.19.0`** (whole-repo default & `--compress` packer)
- **Compiler Oracles:** **TypeScript `7.1.2`** native Compiler API (`zod`, `hono`, `xstate`), **Pyright `1.1.414`** (`requests`, `fastapi`), and **tree-sitter-rust** AST ground truth (`ripgrep`).

## Artifacts & Reproducible Scripts

| Suite | Script | Raw JSON | Scope |
| :--- | :--- | :--- | :--- |
| **1. Speed, Indexing & Resources** | [`bench_indep_speed.py`](../../harness/bench_indep_speed.py) | [`speed_resources.json`](speed_resources.json) | 6 repos × 10 tools; cold index, disk, Windows Peak RSS/Job mem, 1-file edit latency, 90 symbol queries |
| **2. Zero-Bias Git-Commit Retrieval** | [`bench_indep_retrieval.py`](../../harness/bench_indep_retrieval.py) | [`retrieval_localization.json`](retrieval_localization.json) | 180 real git commits (30/repo), 0 explicit filenames; `short_query` & `full_report_redacted`; 1,000-resample bootstrap 95% CIs |
| **3. Compiler-Oracle Call Graphs & Multi-Hop** | [`bench_indep_semantic.py`](../../harness/bench_indep_semantic.py) | [`semantic_graphs.json`](semantic_graphs.json) | 200 targets / 411 GT edges / 125 2–4 hop chains (`tsc` + `pyright`) + 25 Rust targets on `ripgrep` |
| **4. Context Budgets, Architecture & Staleness** | [`bench_indep_context_arch.py`](../../harness/bench_indep_context_arch.py) | [`context_architecture.json`](context_architecture.json) | 75 real commits × 4 token budgets (500–4k) vs `head-1`/Semble/CBM/rg; Repomix; architecture graphs; live-mutation staleness audit |

## Full Objective Report

See [`docs/BENCHMARKS.md`](../../../docs/BENCHMARKS.md) for the complete side-by-side tables, objective win/tie/loss verdicts across all 7 dimensions, and prioritized engineering gap analysis.
