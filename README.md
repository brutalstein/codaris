<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.svg">
  <img src="docs/assets/cover-light.svg" width="100%" alt="Codaris: local-first, evidence-backed code intelligence engine for Windows, macOS, and Linux. Codebase lines drawn as grey bars with the eleven places Codaris returned for one question highlighted in amber.">
</picture>

<p align="center">
  <strong>Local-first, evidence-backed code intelligence engine and MCP server in Rust.</strong><br>
  Cross-platform native binaries for <strong>Windows</strong>, <strong>macOS</strong>, and <strong>Linux</strong> &bull; Zero <code>unsafe</code> &bull; Zero cloud upload &bull; Zero LLM calls per query
</p>

<p align="center">
  <a href="https://github.com/brutalstein/codaris/actions/workflows/ci.yml"><img src="https://github.com/brutalstein/codaris/actions/workflows/ci.yml/badge.svg" alt="CI & Cross-Platform Release"></a>
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-2563eb" alt="Platforms: Windows, macOS, Linux">
  <img src="https://img.shields.io/badge/rust-1.89%2B%20(forbid%20unsafe)-orange" alt="Rust 1.89+ forbid unsafe">
  <img src="https://img.shields.io/badge/MCP%20tools-15%20(JSON--RPC%20stdio)-059669" alt="15 MCP Tools">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-slate" alt="MIT License"></a>
</p>

---

Codaris maintains a private, local SQLite/FTS5 + Tree-sitter + static-analysis index on your machine and gives **Claude Code**, **OpenAI Codex**, or your terminal hash-verified file paths, line ranges, call chains, and architecture maps — **without replacing your official AI client, touching its credentials, or running an LLM per lookup**.

```console
$ codaris context "who calls `should_strip_auth`"

definition  src/requests/sessions.py:128-158    def should_strip_auth(self, old_url, new_url):
call        src/requests/sessions.py:290        if "Authorization" in headers and self.should_strip_auth(
call test   tests/test_requests.py:1916         assert s.should_strip_auth(
...
coverage `should_strip_auth`: all 2 indexed files containing it were scanned; every code occurrence is shown
```

Every returned line is re-verified against the live file's **BLAKE3 digest** before output. Stale lines are counted and discarded, never fabricated.

---

## Install (Windows, macOS & Linux)

Prebuilt, SHA-256-verified release archives with CycloneDX SBOMs and GitHub build-provenance attestations are published via GitHub Actions for all three operating systems.

### One-line CLI install

**macOS (Apple Silicon & Intel) and Linux (x64 & ARM64)**
```sh
curl -fsSL https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.sh | sh
```

**Windows (x64 & ARM64, PowerShell)**
```powershell
irm https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.ps1 | iex
```

### Release artifacts & verification

| Platform | Target Triple | CLI + Plugin Archive | Self-Contained Claude Plugin |
| :--- | :--- | :--- | :--- |
| **Windows x64** | `x86_64-pc-windows-msvc` | `codaris-windows-x64.zip` | `codaris-claude-plugin-windows-x64.zip` |
| **macOS Apple Silicon** | `aarch64-apple-darwin` | `codaris-macos-arm64.tar.gz` | `codaris-claude-plugin-macos-arm64.tar.gz` |
| **macOS Intel** | `x86_64-apple-darwin` | `codaris-macos-x64.tar.gz` | `codaris-claude-plugin-macos-x64.tar.gz` |
| **Linux x64** | `x86_64-unknown-linux-gnu` | `codaris-linux-x64.tar.gz` | `codaris-claude-plugin-linux-x64.tar.gz` |
| **Linux ARM64** | `aarch64-unknown-linux-gnu` | `codaris-linux-arm64.tar.gz` | `codaris-claude-plugin-linux-arm64.tar.gz` |

Verify any downloaded archive before running it:
```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
gh attestation verify codaris-macos-arm64.tar.gz --repo brutalstein/codaris
```

> **Code-signing notice:** Unless signing secrets are configured for a release tag, binaries are **not** Authenticode-signed or Apple-notarized. Always verify the `.sha256` file and GitHub build-provenance attestation.

### Connect your coding agent

**Claude Code (via marketplace — works on Windows, macOS, Linux once `codaris` is on `PATH`)**
```sh
claude plugin marketplace add brutalstein/codaris
claude plugin install codaris@codaris-marketplace
```
*(Or extract the self-contained `codaris-claude-plugin-<platform>` archive and run `claude --plugin-dir /path/to/codaris-plugin` with zero `PATH` dependency.)*

**OpenAI Codex**
```sh
# macOS / Linux
./plugin/scripts/install-codex.sh --binary "$(command -v codaris)"
```
```powershell
# Windows (PowerShell)
.\plugin\scripts\install-codex.ps1 -Binary (Get-Command codaris.exe).Source
```

**Antigravity**
```sh
codaris mcp-config antigravity
```
Merge what it prints into `~/.gemini/config/mcp_config.json` (all projects) or `<project>/.agents/mcp_config.json` (one project), then refresh the MCP servers. Antigravity may start servers in your home folder; Codaris then uses the folder it reports, or the one the model names. To fix one project for good, add `--project <folder>`. The same command knows `cursor`, `claude`, `codex` and `other`.

### Build from source or package managers

- **Build from source (Rust 1.89+):** `cargo build --locked --release -p codaris`
- **Cargo Binstall:** `cargo binstall codaris` *(via `[package.metadata.binstall]`)*
- **Homebrew / Scoop templates:** Ready-to-use manifests live under [`packaging/homebrew/codaris.rb`](packaging/homebrew/codaris.rb) and [`packaging/scoop/codaris.json`](packaging/scoop/codaris.json).
- **Shell completions:** `codaris completions <bash|zsh|fish|powershell>`
- **Machine-readable diagnostics:** `codaris doctor --json` and `codaris status --json`

---

## Where Codaris Stands Today (Objective Competitive Assessment)

Every claim in this repository is backed by committed raw runs under [`validation/results/`](validation/results/), summarized in [`docs/EVIDENCE.md`](docs/EVIDENCE.md), and detailed across **10 real installed open-source competitors on 6 pinned public repositories** in [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md). All charts below are generated programmatically from committed JSON artifacts by [`docs/assets/render.py`](docs/assets/render.py) — zero hand-edited numbers.

### Independent 10-Competitor Head-to-Head (`v0.3.0` → `v0.4.0`, Zero Author Queries)

Evaluated head-to-head on native Windows x64 across **6 pinned public repositories** (`psf/requests`, `BurntSushi/ripgrep`, `honojs/hono`, `colinhacks/zod`, `statelyai/xstate`, `fastapi/fastapi` — 7,989 files) using **TypeScript 7.1.2**, **Pyright 1.1.414**, **tree-sitter-rust**, and **180 real git commits** (0 filenames; Codaris purely lexical, 0 MB model):

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-independent-accuracy-dark.svg">
  <img src="docs/assets/benchmark-independent-accuracy-light.svg" width="100%" alt="Independent accuracy benchmarks comparing Codaris v0.3.0 and v0.4.0 against Semble 0.9.2, Repowise 0.66.0, Graphify 0.9.137, codebase-memory-mcp 0.13.0, Universal Ctags 6.2.1, ripgrep 16.0.0, ast-grep 0.44.1, and head-1 control.">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-independent-speed-dark.svg">
  <img src="docs/assets/benchmark-independent-speed-light.svg" width="100%" alt="Independent speed and latency benchmarks comparing Codaris v0.3.0 and v0.4.0 against Semble 0.9.2, ripgrep 16.0.0, git grep 2.51.2, Universal Ctags 6.2.1, ast-grep 0.44.1, and codebase-memory-mcp 0.13.0.">
</picture>

> See **[`docs/BENCHMARKS.md`](docs/BENCHMARKS.md)** for full per-repo tables, paired `v0.3.0 → v0.4.0` deltas, Repomix whole-repo packing, live-disk staleness audit (`0/2` stale lines — only passing indexed tool), and honest remaining weak spots (`xstate` single-query `trace(callers)` p99 `1,916 ms`, Rust non-typed call graphs, cold CLI p50 vs. `rg`, and 4k-budget file recall tradeoff).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/competitive-scorecard-dark.svg">
  <img src="docs/assets/competitive-scorecard-light.svg" width="100%" alt="Codaris Competitive Standing Matrix comparing Codaris across 12 domains against Semble, Codegraph, Repowise, Codebase Memory, LocAgent, SweRankEmbed-Small, Graphify, and built-in tools.">
</picture>

### Executive Summary: Strengths, Ties & Weaknesses

| Tier | What the Evidence Proves |
| :--- | :--- |
| **Clear Strengths** *(95% CI excludes zero on held-out / compiler-oracle sets)* | &bull; **Multi-hop known-ends path tracing** (`92.7%` exact chain accuracy, `99.7%` step precision across 840 compiler-oracle questions on 39 fresh repos — `+29.2 pp` over Codegraph, `+29.9 pp` over Repowise, `+36.4 pp` over Codebase Memory, `+33.3 pp` over LocAgent Python).<br>&bull; **Static call-edge accuracy in TS/JS/Python** (`98.9%` F1 on 20 held-out repos; `+6.1 pp` pooled edge F1 over both Codegraph and Repowise across 32 repos, winning 28/32 and 31/32 repos respectively).<br>&bull; **Whole bug report file localization** (`54.4%` Hit@1 / `85.2%` Hit@5 on 237 unseen SWE-Explore issues — `+15.2` to `+16.0 pp` Hit@1 over Semble 0.9.2).<br>&bull; **Agent-worded file retrieval** (`80.2%` Hit@1 / `0.887` NDCG@10 on 832 queries — `+12.7 pp` Hit@1 over Semble; `+9.2 pp` even without the optional 17.6 MB model).<br>&bull; **Zero-LLM function localization on diverse repos** (`50.0%` Hit@1 / `81.9%` Hit@5 on 232 fresh SWE-rebench-V2 issues — `+16.8 pp` Hit@1 and `+15.5 pp` Hit@5 over SweRankEmbed-Small at ~27 ms warm).<br>&bull; **Architecture dependencies & QA vs. Graphify (code-only)** (`99.5%` P / `99.2%` R file dependencies in TS/Py; `90.5%` key facts @ 4k tokens vs. Graphify `59.8%`; 5–9&times; faster cold build and 44–110&times; faster incremental edit update).<br>&bull; **Claude Code navigation tokens (Haiku 4.5)** (`-23.7%` tokens and `-1.50` turns on held-out navigation tasks, 12/12 correct). |
| **Statistical Ties / Mixed** *(95% CI crosses zero or narrow margin)* | &bull; **Original Semble questions without optional model** (`+0.008` to `+0.013` NDCG@10, CI crosses zero; Recall@10 tied even with model).<br>&bull; **Short issue titles & commit subjects vs. Semble** (120 issues, 109 commits: Hit@1/MRR statistically tied; Semble numerically ahead on commit Hit@3/5).<br>&bull; **Loc-Bench Python function localization** (`59.7%` Acc@10 vs. SweRankEmbed-Small `58.6%` and LocAgent `59.3%`).<br>&bull; **Architecture component parts vs. simple 2nd-level folders** (`75.9%` vs. `70.7%` Pair F1 on 47 fresh repos — barely clears chance at `+5.2 [+0.0, +10.3]`; tied on 9 academic systems `64.6%` vs. `59.9%`).<br>&bull; **2-step impact analysis vs. Codegraph** (`88.5%` P / `62.0%` R vs. `84.7%` / `63.1%` on Held-out 2). |
| **Honest Weaknesses & Unmet Targets** *(where rivals beat Codaris or goals were missed)* | &bull; **Query latency & tail spikes**: Semble is **2.75&times; faster at median** (`2.2 ms` vs. `6.1 ms`) and **6.7&times; faster at p95** (`8.1 ms` vs. `54.3 ms`). On call-graph lookups (`xstate`), Codegraph is **0.2 ms p50 / 0.5 ms p99** while Codaris's demand-driven parser hits **1,096 ms p99** and uses more server RAM (`32–135 MB` vs. `22–27 MB`).<br>&bull; **SWE-bench Lite (12 large Python repos)**: Codaris (`66.1%` Acc@10) **loses** to SweRankEmbed-Small (`74.5%`), LocAgent (`77.4%`), SweRankEmbed-Large (`82.1%`), and LLM rerankers (`88.7%`).<br>&bull; **Missed internal accuracy targets**: Function localization missed all three targets (`50.0%` vs. `60%` Hit@1, `81.9%` vs. `85%` Hit@5, `79.0%` vs. `90%` Recall@20; TypeScript Hit@1 is `45.6%`). Architecture component Pair F1 missed `85%` (`75.9%`), and naming the right part first from words succeeds only `39.2%` of the time.<br>&bull; **Held-out 2 TypeScript `any` failure**: As registered, Codaris call-site F1 **lost** to Repowise (`88.0%`) and Codegraph (`85.8%`) at `77.1%` due to untyped `rxjs` `any` receivers (`92.4%` after post-hoc `any` rule; TS recall still `82.4%–83.7%`). At that v0.4.0 checkpoint, typed binding covered **TS/JS/Python only**; Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby were added later and are measured apart, in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).<br>&bull; **Plain-word multi-hop & false completeness**: Only `32.5%` of plain-word questions return the full chain at 2,000 tokens (up to `1.77 s` p50), `codaris_investigate` loses to `codaris_context` on SWE-QA (`38.2%` vs. `48.9%`), and `31/52` missed known-ends chains were falsely labelled "fully followed".<br>&bull; **Payload size & live agent cost**: Codebase Memory tree output is smaller on 3 of 4 corpora. Live Claude Code **concept** tasks cost `+14.0k [+2.4k, +20.0k]` **more** tokens. Opt-in session hooks cut tool calls (`-20%` to `-37%`) but **increase dollar cost** (`+55%` on single questions, `+9%` Run 4, `+48%` on `hono`). |

---

## Benchmark Evidence

### 1. File Retrieval & Full Bug Reports vs. Semble 0.9.2

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-retrieval-dark.svg">
  <img src="docs/assets/benchmark-retrieval-light.svg" width="100%" alt="File retrieval and bug report localization comparison against Semble 0.9.2 with 95% bootstrap confidence intervals.">
</picture>

| Benchmark | Split & Provenance | Codaris (+17MB Model) | Codaris (Lexical) | Semble 0.9.2 | Delta vs. Semble [95% CI] | Raw Results |
| :--- | :--- | :---: | :---: | :---: | :---: | :--- |
| **Published Questions** | n=832, 42 repos (Round 1, scored once) | **82.0%** H@1 / **0.895** NDCG | 77.8% / 0.873 | 75.7% / 0.865 | +model: **+6.3 pp [+2.0, +10.7]**; lex: +2.0 pp (tie) | [`20261225-semble-heldout`](validation/results/20261225-semble-heldout/NOTE.md) |
| **Agent-Worded Questions** | n=832, 42 repos (6 held-out templates) | **80.2%** H@1 / **0.887** NDCG | **76.7%** / **0.868** | 67.4% / 0.814 | +model: **+12.7 pp [+8.0, +17.5]**; lex: **+9.2 pp** | [`20261225-round2`](validation/results/20261225-round2/NOTE.md) |
| **Full Bug Reports** | n=237, 32 unseen repos (scored once) | **54.4%** H@1 / **85.2%** H@5 | **53.6%** / **83.5%** | 38.4% / 63.7% | +model: **+16.0 pp [+7.8, +24.6]**; lex: **+15.2 pp** | [`20261225-issue-reports`](validation/results/20261225-issue-reports/NOTE.md) |
| **Commit Subjects** | n=109 (zod & ripgrep) | 44.0% H@1 | 45.9% H@1 | 38.5% H@1 | +5.5 pp [-1.8, +12.8] (**tie**; Semble leads H@3/5) | [`20261225-round2`](validation/results/20261225-round2/NOTE.md) |
| **Issue Titles Alone** | n=120 (zod & ripgrep) | 51.7% H@1 | 45.8% H@1 | 48.3% H@1 | +3.3 pp [-4.2, +10.8] (**tie**) | [`20261225-round2`](validation/results/20261225-round2/NOTE.md) |

> **Caveat on token-budgeted line selection (`20261225-region-budget`):** On 140 fresh SWE-Explore issues at 2,000 tokens, Codaris beats Semble on line F1 (`0.198` vs. `0.051`), but a trivial control that prints the top-ranked file from line 1 (`head-1`) achieves higher line precision/recall (`0.770 / 0.226` vs. `0.705 / 0.141`) while showing half as many needed files (`0.307` vs. `0.632`). On Semble's file-level budget benchmark, truncating Semble's chunks to 3 lines outperforms Codaris at 500–2,000 tokens.

---

### 2. Function-Level Bug Localization vs. Neural & LLM Retrievers

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-functions-dark.svg">
  <img src="docs/assets/benchmark-functions-light.svg" width="100%" alt="Function localization comparison on 232 fresh multi-language reports versus SweRankEmbed-Small and public Python benchmarks SWE-bench Lite and Loc-Bench.">
</picture>

- **Where Codaris wins:** Across **232 fresh reports on 93 unseen JS/TS/Python repositories** ([`20261226-function-localization-2`](validation/results/20261226-function-localization-2/NOTE.md)), Codaris reaches **50.0% Hit@1**, **81.9% Hit@5**, and **79.0% Recall@20** (`63.5` MRR), beating `SweRankEmbed-Small` on every metric (`+16.8 pp` Hit@1, `+15.5 pp` Hit@5, `+11.6 pp` Recall@20) — including on the 38 larger repositories alone — with zero GPU or LLM inference (~27 ms warm, 40 MiB p99 RAM).
- **Where Codaris loses:** On **SWE-bench Lite** (12 large Python repos, n=274, [`20261225-function-localization`](validation/results/20261225-function-localization/NOTE.md)), Codaris's `66.1%` Acc@10 trails `SweRankEmbed-Small` (`74.5%`), `LocAgent` (`77.4%`), `SweRankEmbed-Large` (`82.1%`), and `SweRankEmbed-L + LLM` (`88.7%`). On **Loc-Bench** (n=558), Codaris (`59.7%`) ties `SweRankEmbed-Small` (`58.6%`) and `LocAgent` (`59.3%`). All three pre-registered internal targets (`60% / 85% / 90%`) remain unmet, and call relations failed to improve ordering so they are shown as context only.

---

### 3. Static Call Graphs, Multi-Hop Paths & Architecture Recovery

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-structural-dark.svg">
  <img src="docs/assets/benchmark-structural-light.svg" width="100%" alt="Static call-edge F1, 840 multi-hop path accuracy, architecture component recovery Pair F1, and architectural QA key facts against Codegraph, Repowise, Codebase Memory, LocAgent, and Graphify.">
</picture>

- **Static Call Graphs (`20261225-semantic-relations`):** Checked against TypeScript 5.9 and Pyright 1.1.414 on 32 held-out repositories. On Held-out 1 (20 repos), shipped `codaris_trace` achieves **99.7% P / 98.0% R / 98.9% F1** on call edges and **98.5% F1** on call sites, outperforming Codegraph (`90.9%` edge / `83.9%` site), Repowise (`89.8%` / `87.0%`), and Codebase Memory (`74.2%` / `50.6%`). **Honest failure on Held-out 2 (12 repos):** As registered, call-site F1 fell to **77.1%** (losing to Repowise `88.0%` and Codegraph `85.8%`) due to 20,192 untyped `any` calls in `rxjs`; under the post-hoc `any`-unjudged rule it reaches `92.4%` (`82.4%–83.7%` TS recall).
- **Multi-Hop Investigation (`20261226-multi-hop-investigation`):** Across **840 compiler-generated known-ends questions on 39 fresh repositories**, `codaris_investigate` achieves **92.7% full-chain accuracy** and **99.7% step precision** (`+29.2 pp` over Codegraph, `+29.9 pp` over Repowise, `+36.4 pp` over Codebase Memory; on Python `91.7%` vs. LocAgent `58.3%`). Weaknesses: possible-dispatch accuracy is `79.3%`, plain-word queries find the full chain only `32.5%` of the time at 2,000 tokens, and `31/52` missed known-ends chains were erroneously marked fully followed.
- **Architecture Recovery (`20261226-architecture`):** Across 47 unseen maintainer-labelled repositories, Codaris recovers **99.5% precise / 99.2% complete** TS/Py file dependencies (Rust: `98.3% / 92.9%`) and answers **90.5%** of architectural QA key facts at 4,000 tokens vs. Graphify's `59.8%` (`+30.6 pp`). Component Pair F1 (`75.9%`) beats Graphify (`10.9%`) and Leiden (`52.6%`) decisively, but only narrowly beats splitting on second-level folders (`70.7%`, `+5.2 [+0.0, +10.3]`) and misses its `85%` target.

---

### 4. Tradeoffs: Query Speed, Tail Latency & Live Agent Economics

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-tradeoffs-dark.svg">
  <img src="docs/assets/benchmark-tradeoffs-light.svg" width="100%" alt="Latency deficits versus Semble and Codegraph, Claude Code A/B token savings vs session hook cost increases, and live Codex bugfix pilot tokens.">
</picture>

- **Why Semble & Codegraph are faster per query:** Codaris re-hashes live source files on every returned hit and parses TS/JS/Python files on demand instead of maintaining a permanent materialized call graph. That keeps cold indexing memory tiny (`20–45 MB` vs. `124–485 MB` for rivals) and edit updates fast (`0.05–0.11 s`), at the expense of higher median query latency (`6.1 ms` vs. Semble `2.2 ms`) and heavy p99 spikes on complex TypeScript graphs (`1,096 ms` on `xstate` vs. Codegraph `0.5 ms`).
- **Live agent sessions (no inflated ROI claims):**
  - **Claude Code A/B (108 sessions, Haiku 4.5, [`CLAUDE_AB_RESULTS.md`](validation/campaigns/vnext/CLAUDE_AB_RESULTS.md)):** `-23.7%` tokens (`-1.50` turns, 12/12 correct) on held-out navigation tasks and `-15.9%` across all 12 tasks. **Not proven** on traces, bug fixes, or Sonnet/Opus; concept tasks (`t3`) cost **`+14.0k [+2.4k, +20.0k]` more tokens**.
  - **Codex Bugfix Pilot (6 sessions, [`20261029-locality-bugfix-live`](validation/results/20261029-locality-bugfix-live/NOTE.md)):** All 3 tools passed 2/2. Codaris used `-31.6%` fewer tokens than Graphify (`495k` vs. `724k`), but **`+17.9%` more than Codebase Memory** (`420k`) and had slower model wall time (`81.0 s` vs. `70.9 s`).
  - **Opt-in Session Hooks ([`20261228-session-hooks`](validation/results/20261228-session-hooks/NOTE.md), [`20261228-hooks-large-projects`](validation/results/20261228-hooks-large-projects/NOTE.md)):** Reduce exploratory tool calls by **20%–37%** without hurting answer accuracy, but **do not reliably save money** (`+55%` cost on single questions, `+9% [-8, +35]` in Run 4, `-16% [-30, +18]` on large repos, `+48%` on `hono`).

### 5. Production Engine Benchmarks: v0.2.0 vs. v0.3.0 (Native Windows x64)

Paired back-to-back runs of the frozen `v0.2.0` binary and `v0.3.0` on the same Windows x64 machine (32 logical cores, MSVC `+crt-static`), reproducible offline via `python validation/harness/production_bench.py`:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-production-dark.svg">
  <img src="docs/assets/benchmark-production-light.svg" width="100%" alt="Paired v0.2.0 vs v0.3.0 production benchmarks on native Windows x64: warm MCP latency, parallel cold indexing, semantic ambient scan speed, and 11-check semantic accuracy suite.">
</picture>

| Benchmark (Native Windows x64) | Codaris v0.2.0 | Codaris v0.3.0 | Speedup / Delta | Raw Results |
| :--- | :---: | :---: | :---: | :--- |
| **Warm MCP `codaris_refresh_semantic` (5k polyglot p50)** | 267.31 ms | **1.66 ms** | **161.0&times; faster** | [`20261228-production-benchmarks`](validation/results/20261228-production-benchmarks/NOTE.md) |
| **Warm MCP `codaris_graph_symbol` (5k polyglot p50)** | 250.45 ms | **1.82 ms** | **137.6&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Warm MCP `codaris_architecture` overview (5k polyglot p50)** | 55.48 ms | **0.75 ms** | **74.0&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Warm MCP `codaris_overview` (5k polyglot p50)** | 261.78 ms | **4.55 ms** | **57.5&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Warm MCP `codaris_rank` / `codaris_benchmark` (5k p50)** | 260.8 / 261.8 ms | **11.9 / 10.2 ms** | **21.9&times;–25.7&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Warm MCP `codaris_impact` / `codaris_blast_radius` (5k p50)** | 286.2 / 291.7 ms | **23.7 / 23.5 ms** | **12.1&times;–12.4&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Warm MCP `codaris_find_symbol` / `codaris_symbols` (5k p50)** | 1.27 / 1.37 ms | **0.47 / 0.62 ms** | **2.2&times;–2.7&times; faster** | [`comparison-v0.2.0-vs-v0.3.0.json`](validation/results/20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json) |
| **Parallel Cold Index (Real repo 1.1k / 5k / 10k polyglot)** | 2.50s / 7.83s / 15.76s | **1.39s / 4.56s / 10.77s** | **1.46&times;–1.79&times; faster** | [`candidate-v0.3.0.json`](validation/results/20261228-production-benchmarks/candidate-v0.3.0.json) |
| **Semantic First TS / Post-Edit TS Query (400-file suite)** | 89.95 / 71.32 ms | **39.62 / 22.81 ms** | **2.27&times;–3.13&times; faster** | [`candidate-v0.3.0.json`](validation/results/20261228-production-benchmarks/candidate-v0.3.0.json) |
| **Semantic Completeness & Dispatch Regression Suite** | 4 / 11 (36%) | **11 / 11 (100%)** | **+7 fixed classes** | [`candidate-v0.3.0.json`](validation/results/20261228-production-benchmarks/candidate-v0.3.0.json) |

> **Honest v0.3.0 tradeoffs:** Enabling a 32 MiB SQLite page cache (`PRAGMA cache_size=-32768`) accelerated cold indexing by `1.46×–1.79×` while raising 10,000-file cold-index peak RSS from `32.4 MB` to `49.7 MB`. The synthetic 5,000-file polyglot and 400-file semantic suites validate engine speedups and bug fixes locally on Windows, but do **not** replace re-running the large Linux multi-repo accuracy campaigns (`validation/results/20261225-*` and `20261226-*`).

### 6. Real Issues & Five Compilers: `main` before 0.5.0 vs. 0.5.0 (Linux)

- **351 issues of 24 open projects in nine languages:** the first file named is one the fix changed for **67.2%** (`63.2%` before, plain BM25 `36.8%`), one of ten for **92.6%** (`86.0%`, `80.3%`). C++ gains most; Rust is weakest at `48.9%` and did not change.
- **Calls in Java, C#, C and C++ against javac, Roslyn and clang (15 projects):** F1 `98.9–99.8`, `96.8–98.4`, `98.9–99.4` and `92.2–98.7`. On C++ projects nobody tuned on it began between `41` and `99`.
- **Calls in PHP, Kotlin and Ruby against PHPStan, the Kotlin compiler and the running tests (19 projects):** F1 `98.8–99.9`, `96.7–99.5` and `83.0–97.3`. The first run on a project not seen before gave `97.7–100`, `85.2–98.5` and `77.7–93.8`: [note](validation/results/20261230-language-engines/NOTE.md).
- What was tuned on what, the losses and the scripts: [`20261230-open-projects`](validation/results/20261230-open-projects/NOTE.md).

### Before You Quote These Numbers

1. **OS provenance:** December 2026 competitive multi-repo accuracy studies were measured on **Linux**; the October 2026 lookup/scaling/live studies and December 2026 `v0.3.0` paired production benchmarks were measured on **native Windows x64**. Cross-platform CI validates correctness, stress durability (`section5_stress`), and offline harnesses on Windows, macOS, and Linux.
2. **Synthetic agent phrasing:** The 832 agent-worded queries used six held-out author templates rather than recorded production transcripts.
3. **Retrieval &ne; end-to-end bugfix superiority:** Better file/function/path ranking has **not** yet been proven to increase end-to-end agent bug-fixing pass rates across Sonnet/Opus/GPT models.

Every raw run — including aborted trials and negative results — is committed under [`validation/results/`](validation/results/) and indexed in [`docs/EVIDENCE.md`](docs/EVIDENCE.md).

---

## Core Commands & Capabilities

| Command | MCP Tool | Purpose |
| :--- | :--- | :--- |
| `codaris context "<task>"` | `codaris_context` | Task-routed definitions, call sites, tests, or bug-report suspects within a token budget (EN/TR intents) |
| `codaris locate <report \| ->` | *(included in `codaris_context`)* | Ranked suspect functions for a pasted bug report with reasons & relations |
| `codaris trace <rel> <sym>` | `codaris_trace` | Static `callers`, `callees`, `references`, `implementations`, `impact`, or `path` (TS/JS/Python/Rust/Go/Java/Kotlin/C#/C/C++/PHP/Ruby; `inferred`/`possible`/`unresolved`) |
| `codaris investigate ...` | `codaris_investigate` | Multi-hop chains (`--from`/`--to` or plain question) with hash-checked step lines |
| `codaris architecture [target]` | `codaris_architecture` | Project parts, packages, entry points, interfaces, import edges, and dependency cycles |
| `codaris look <owner/name>` | `repo` param on 9 tools | Shallow-clone, index, map, and query any GitHub repository locally (`--update`, `--remove`) |
| `codaris search / find-symbol / symbols` | `codaris_search`, `codaris_find_symbol`, `codaris_symbols` | Definition-first FTS5 search, exact cached definitions, and 9-language Tree-sitter inspection |
| `codaris graph-import-{scip,lsp}` / `impact` | `codaris_graph_symbol`, `codaris_impact`, `codaris_blast_radius` | Explicit compiler-backed SCIP protobuf & captured-LSP reference graphs (no live LSP spawned) |
| `codaris index / index-check / forget / doctor` | `codaris_overview`, `codaris_capabilities`, `codaris_refresh_semantic` | Index lifecycle, corruption diagnostics, and cross-platform health checks |

**Supported syntax languages (12):** Rust, Python, TypeScript/TSX, JavaScript/JSX, C, C++, Go, Java, Kotlin, C#, PHP and Ruby. All other UTF-8 text files are indexed lexically. [Capability-by-language matrix](docs/reference.md#language-support-by-capability) distinguishes syntax, native relationships, imported evidence and unsupported analysis.

### Optional 17.6 MB local embedding table

Codaris works out of the box with zero model files. To enable the dense ranking signals shown in the top bar of the retrieval charts, place `model.safetensors` and `tokenizer.json` from [minishlab/blink-code-16M-int8](https://huggingface.co/minishlab/blink-code-16M-int8) (MIT, revision `fab6ed20`) inside `codaris-model/` next to the `codaris` binary (or under `<prefix>/share/codaris/codaris-model` / Codaris's user state directory) and re-run `codaris index`. Both files are strictly verified against pinned file sizes and **BLAKE3 digests**; Codaris never downloads models automatically.

---

## Enterprise Repository Architecture

```text
codaris/
├── crates/
│   ├── codaris-core/        # Cross-platform OS layer (platform.rs), project root, 0700 storage, redaction, scan policy
│   ├── codaris-syntax/      # Bounded 9-language Tree-sitter definition extraction & local Rust receiver hints
│   ├── codaris-semantics/   # Pure, zero-I/O demand-driven static binder for TypeScript, JavaScript, Python, Rust, Go, Java, C#, C & C++
│   ├── codaris-index/       # Parallel SQLite FTS5 + BLAKE3 cache, ranker, embeddings, modular context/ & cached architecture/
│   ├── codaris-relations/   # Static trace/investigate walker + explicit SCIP protobuf & captured-LSP graph adapters
│   ├── codaris-watch/       # Native OS filesystem watcher (ReadDirectoryChangesW / FSEvents / excluded-dir inotify)
│   ├── codaris-mcp/         # Modular JSON-RPC stdio server (transport, schema, tools, lib) — all 14 DB tools watcher-backed
│   └── codaris-cli/         # Native `codaris` binary, CLI subcommands, `--json` diagnostics, completions, `look`, opt-in `hook`
├── packaging/              # Homebrew formula (`homebrew/codaris.rb`) & Scoop manifest (`scoop/codaris.json`)
├── plugin/                 # Cross-platform Claude Code & Codex plugin manifests, skills & OS launchers (.sh / .ps1)
├── scripts/                # End-user installers (install.sh, install.ps1) & deterministic release packager
├── docs/                   # Architecture, technical reference, ADRs, EVIDENCE.md & programmatic SVG chart generator
└── validation/             # Offline security/hardening/plugin harnesses & committed benchmark result archive
```

Deep dives: [Architecture](docs/architecture.md) &bull; [Technical Reference](docs/reference.md) &bull; [Evidence Ledger](docs/EVIDENCE.md) &bull; [Security Policy](SECURITY.md) &bull; [Roadmap](docs/roadmap.md) &bull; [Changelog](CHANGELOG.md)

---

## Security & Privacy Guarantees

- **100% local indexing, zero telemetry:** No daemon ports, no accounts, no analytics. Only `codaris look` touches the network (explicit user invocation, HTTPS-only `git`, hooks/LFS/submodules disabled).
- **Memory & failure safety:** `#![forbid(unsafe_code)]` across 7 of 8 crates (with `unsafe_code = "deny"` workspace-wide and a single narrow, audited `kernel32.dll` metadata FFI module in `codaris-core::win_meta` on Windows), `#![deny(clippy::unwrap_used)]`, and `#![deny(clippy::expect_used)]`; corrupt SQLite caches fail closed without destroying forensic evidence.
- **User-private local storage:** Indexes live strictly outside source repositories (`%LOCALAPPDATA%\Codaris` with user ACLs on Windows; `~/Library/Application Support/Codaris` on macOS and `~/.local/share/Codaris` on Linux with `0700` directory and `0600` DB permissions). Freed SQLite pages are zeroed (`secure_delete`), and full-text segments are merged when files are removed.
- **Cloud-placeholder & secret hygiene:** Skips OneDrive/Cloud Files offline placeholders on Windows and APFS `SF_DATALESS`/`.icloud` stubs on macOS without triggering downloads; excludes `.env*`, private keys (`id_rsa`, `id_ed25519`, `*.pem`, `*.key`, `*.ppk`, etc.), and `.ssh`/`.aws`/`.kube` trees, and redacts common secret patterns plus multiline private key bodies in excerpts. *(Defense-in-depth, not a complete secret scanner.)*
- **Supply-chain controls:** Locked `Cargo.lock`, multi-target `deny.toml` (all 6 OS/arch targets), CI `cargo audit --deny warnings`, CycloneDX 1.5 SBOMs, and GitHub build-provenance attestations.

---

## Development & Verification

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo build --locked --release -p codaris
python3 -m unittest discover -s validation/harness -p 'test_*.py'
python3 docs/assets/render.py
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for ranking measurement rules.

---

MIT License. Codaris is an independent open-source project with no affiliation with Anthropic, OpenAI, or the authors of Semble, Codegraph, Repowise, Codebase Memory, LocAgent, SweRank, or Graphify.
