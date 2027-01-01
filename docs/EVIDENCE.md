# Evidence status

Living summary of what Codaris has demonstrated, as of **2026-12-29**
(version 0.4.0). Every number points to a committed run under
`validation/results/` or a campaign record; campaign records themselves are
historical and are not rewritten.

## Real issues, calls and speed beside other tools — 2026-12-31 (0.5.0)

- 1,148 issues of SWE-bench Multilingual, SWE-bench Lite and Loc-Bench, opened once with a frozen order of files: a right file first in 64.0% against 37.7% for Semble 0.9.2,
  a changed line within 1,000 tokens in 43.0% against 17.6%. [Note](../validation/results/20261231-real-issues/NOTE.md), with what went down (Rust).
- Calls of 36 projects nobody had looked at, against compilers, exact definitions only: ahead of Repowise 0.66 and codegraph 1.6.7 in nine of twelve languages; behind codegraph in C
  (93.0 against 98.4) and behind Repowise in Rust (93.5 against 94.6) and Java (98.9 against 99.9). [Results](../validation/results/20270101-calls/RESULTS.md).
- Beside Semble as MCP servers: first answer 2 to 18 times sooner, 4 to 14 times less memory; later answers slower in small and middle projects. [Note](../validation/results/20261231-rivals/NOTE.md).
- Not proven: that an agent finishes more tasks or uses fewer tokens in all with 0.5.0. The runs with agents below are of older versions.

## Independent 10-competitor benchmarks & v0.4.0 upgrades — 2026-12-29

Zero-author-bias head-to-head evaluation on **6 pinned independent public OSS repositories** (`psf/requests`, `BurntSushi/ripgrep`, `honojs/hono`, `colinhacks/zod`, `statelyai/xstate`, `fastapi/fastapi`; 7,989 tracked files) against **10 real installed competitors** (`ripgrep 16.0.0`, `git grep 2.51.2`, `Universal Ctags 6.2.1`, `ast-grep 0.44.1`, `Semble 0.9.2`, `codebase-memory-mcp 0.13.0`, `Repowise 0.66.0`, `Graphify 0.9.137`, `Repomix 1.19.0`) graded against **TypeScript 7.1.2**, **Pyright 1.1.414**, **tree-sitter-rust**, and **180 real unseen git commits** (0 filenames; Codaris purely lexical, 0 MB model):
- **Static call graphs & multi-hop (200 targets, 411 GT edges, 125 2–4-hop chains):** `v0.3.0 → v0.4.0` pooled Caller F1 **`97.2% → 98.2%`** (`+10.0 pp` over #2 `Repowise 88.2%`), pooled Multi-Hop **`94.4/95.2% → 97.6%`** (`122/125`; `xstate` `80/84% → 96.0%`), **`0.0%` false completeness (`0/125`)**, median repo p50 **`3.56 → 2.01 ms`**, max repo p95 **`534.2 → 95.8 ms` (5.57× faster)**. **Honest limits:** 2 ultra-common `trace(callers)` targets still spike (`3,848 ms` `xstate`, `1,136 ms` `fastapi`), and `codaris_trace` remains TS/JS/Python-only (`0%` on Rust `ripgrep`; fallback `codaris_context` has `45.9%` wrong-type callers on overloaded Rust methods vs. `0%` for `Repowise`/`CBM`/`Graphify`).
- **Zero-bias bug-fix retrieval (180 real git commits, 0 filenames):** Full reports `codaris_context` Hit@1 **`63.3% → 68.3%`** (`+6.1 pp` over hybrid neural `Semble 0.9.2`), MRR@10 **`0.721 → 0.761`** (`+4.5 pp` vs. `Semble 0.717`, `p>0 = 0.968`), p95 **`284.5 → 113.0 ms`**; short queries `#1` on every metric (`56.7%` H@1 / `0.674` MRR / `0.701` NDCG; 95% CI vs. `Semble` still crosses zero); crushes `ripgrep_bm25`, `ctags`, and `CBM` by `+0.25 to +0.34` MRR (`p>0 = 1.000`).
- **Speed, indexing & 1-file edit latency (90 mined symbols × 6 repos):** Warm MCP `codaris_search` p50 **`13.16 → 4.38 ms` (3.0× faster, beats `Semble` `6.03 ms` pooled)** and p99 **`48.8 → 14.0 ms`**; `codaris_find_symbol` **`0.48 ms`** p50 / **`1.46 ms`** p99; `codaris_rank` **`8.00 ms`** p50; cold CLI `codaris search` p95 **`635.4 → 178.8 ms` (3.55× faster)**; `fastapi` cold index **`5.97 → 3.95 s` (1.51×)**; 1-file edit **`32.4–44.2 ms`** (beats stateless `rg` `48–107 ms` on all 3 repos). **Honest limits:** cold CLI p50 (`139 ms`) still trails stateless `rg` (`45 ms`), and `fastapi` disk (`49 MB`) trails `ctags` (`9.3 MB`) and `Semble` (`24.1 MB`).
- **Token-budget context packing & staleness safety (75 commits × 4 budgets):** `codaris_context` now leads `Semble` on Hunk Recall at `500`, `1,000`, and `2,000` tokens (`0.223 vs 0.191` @ 1k, `0.261 vs 0.253` @ 2k), boosts Target-File Precision `1.5×–4.7×` (`0.116 → 0.550` @ 2k), beats `head-1` on single-file commits @ 2k (`0.289 vs 0.210`), and remains the **only indexed tool with `0/2` deleted symbols and `0/2` stale lines** after live disk mutation. **Honest tradeoff:** deeper top-file packing lowered File Recall (`0.835 → 0.602` @ 2k) and 4k Hunk Recall (`0.332` vs. `Semble` `0.373`).
- Full tables, methodology, pinned SHAs, and raw JSON links: [`docs/BENCHMARKS.md`](BENCHMARKS.md) and [`validation/results/20261229-independent-competitors/NOTE.md`](../validation/results/20261229-independent-competitors/NOTE.md).

## Production engine & native Windows benchmarks (v0.3.0) — 2026-12-28

Paired back-to-back runs of `v0.2.0` vs. `v0.3.0` (MSVC `+crt-static`) on native Windows x64 (32 logical cores) via `validation/harness/production_bench.py`:
- **Warm MCP p50 latency (5,000-file polyglot repo, 12 reps/tool):** `codaris_refresh_semantic` 267.31 -> 1.66 ms (161.0×), `codaris_graph_symbol` 250.45 -> 1.82 ms (137.6×), `codaris_architecture` overview 55.48 -> 0.75 ms (74.0×), `codaris_overview` 261.78 -> 4.55 ms (57.5×), `codaris_benchmark` 261.75 -> 10.17 ms (25.7×), `codaris_rank` 260.79 -> 11.92 ms (21.9×), `codaris_blast_radius` 291.71 -> 23.49 ms (12.4×), `codaris_impact` 286.18 -> 23.68 ms (12.1×), `codaris_architecture` word 80.58 -> 14.80 ms (5.44×), `codaris_find_symbol` 1.27 -> 0.47 ms (2.70×), `codaris_symbols` 1.37 -> 0.62 ms (2.21×), `codaris_investigate` word 85.16 -> 69.82 ms (1.22×). All 14 DB-backed MCP tools report `warm_sync_examined_max == 0`.
- **Parallel cold indexing:** Real `codaris` repo (1,139 files) 2,496.8 -> 1,392.9 ms (1.79×); polyglot 1k 1,703.5 -> 976.4 ms (1.74×); polyglot 5k 7,826.7 -> 4,564.4 ms (1.71×); polyglot 10k 15,762.1 -> 10,766.5 ms (1.46×). Tradeoff: 32 MiB SQLite page cache increased 10k cold-index peak RSS from 32.4 MB to 49.7 MB.
- **Semantic engine speed & targeted accuracy suite (400-file TS/JS/Python monorepo):** Cold first TS query 89.95 -> 39.62 ms (2.27×); post-edit TS query 71.32 -> 22.81 ms (3.13×); targeted accuracy/completeness checks 4/11 -> 11/11 (false-completeness barriers, high-frequency `set` dispatch, abstract-implements-interface, `.py/.pyi` stub twin, `.d.ts` callable const, nested `dist/esm/types`, sibling Python monorepo).
- **Concurrency:** 4 concurrent readers + 1 writer on 5,000 files passed with 0 errors.
- **Limits:** These paired suites measure engine latency, throughput, and targeted bug classes on native Windows; they do not replace re-running the December 2026 large multi-repo Linux accuracy corpora. [Protocol & raw JSON](../validation/results/20261228-production-benchmarks/NOTE.md).

## What a project is made of — 2026-12-26

71 projects whose maintainers map paths to components, 47 of them held out and scored once. Pair F1 of the parts 75.9% [69.3, 82.0]; Graphify's communities 10.9% (+64.9 [+58.3, +71.1]), its
clustering on Codaris's own graph 40.0% (+35.8 [+29.6, +42.1]), second-level folders 70.7% (+5.2 [+0.0, +10.3]). Nine academic systems: 64.6%, second-level folders 59.9%, within chance. On seven of
them against SARIF: F1 +19.2 [+4.3, +36.4], MoJoFM +5.4 [-7.5, +18.0], within chance. Target of 85% missed.
Dependencies against TypeScript and Pyright: 99.5% precise, 99.2% found, of 175,525; Graphify's imports 83.4% and 95.9%, level between components. Rust: 98.3% and 92.9% on ten projects.
426 questions at 4,000 tokens: 90.5% of the key facts, Graphify 59.8% (+30.6 [+25.0, +36.6]), Codaris before 78.7% (+11.7 [+7.3, +16.3]). A right place is named first in only 39.2%.
Package metadata, hub weights and split thresholds gained nothing beyond chance on held-out projects. Documents were not shown to help find a place.
Not shown: that agents work better, accuracy or speed on Windows, run-time relations; Graphify with a language model was not run.
[Protocol, tables and limits](../validation/results/20261226-architecture/NOTE.md).

## How one definition leads to another — 2026-12-26

840 questions made from the TypeScript checker and Pyright, 39 fresh repositories, scored once; right only if every step is. `codaris_investigate` 92.7%, `codaris_trace path` before 69.6%
(+23.1 [+19.1, +27.5]), Codegraph's graph 63.6% (+29.2 [+24.9, +33.6]), Repowise's 62.9%, Codebase Memory's 56.3%; on Python LocAgent's graph 58.3%, Codaris 91.7%. Step precision 99.7%.
Targets met: 94.2% at 2–3 calls, 93.7% at 4–5, 90.7% of all that have a way. Weakest: possible dispatch 79.3%. Eight of 1,745 steps are called bound and the compiler disagrees.
117 questions in plain words, written by a model, 2,000 tokens: 68.3% of the chain's functions shown, `codaris_context` 9.7%; whole chain 32.5% against 0. Without its paths the tool shows as many
functions: the ranking finds them, the graph shows how they are connected. SWE-QA oracle chunks: 38.2%, `codaris_context` 48.9%, behind.
Not shown: that a missing path means there is none (31 of 52 missed chains were called fully followed), that agents answer or repair better, LocAgent as an agent, data flow or run-time
behaviour, accuracy or speed on Windows. [Protocol, tables and limits](../validation/results/20261226-multi-hop-investigation/NOTE.md).

## Functions a bug report points to, second round — 2026-12-26

232 fresh reports, 93 repositories, scored once by both builds: a changed function first in 50.0%, 45.3% with the first round's build (+4.7 points [+1.2, +8.6]); MRR 63.5, 60.1
(+3.4 [+1.2, +5.7]). In the first five 81.9%, 80.2% (within chance); recall@20 79.0%, 77.3% (within chance). This set is easier than the first, so compare only within it.
Targets missed (60%, 85%, 90%). TypeScript hit@1 45.6%, still the lowest. Call relations no longer order anything; embeddings were tried and left out.
Against SweRankEmbed-Small on all 232: hit@1 +16.8 [+9.5, +24.3], hit@5 +15.5 [+9.1, +22.3], recall@20 +11.6 [+7.0, +16.7]; also on the 38 larger projects alone.
Line recall of `codaris_context` at 500 / 1,000 / 2,000 / 4,000 tokens: 0.038 / 0.096 / 0.169 / 0.294, before the list existed 0.024 / 0.089 / 0.171 / 0.296, so the loss is gone.
Peak memory p99 84 to 40 MiB, slowest warm answers 280 to 174 ms, median 21 to 27 ms, not better.
Not shown: that agents fix more, accuracy or speed on Windows, other languages. The public benchmarks were not run again.
[Protocol, ablations and limits](../validation/results/20261226-function-localization-2/NOTE.md).

## Functions a bug report points to, first round — 2026-12-25

261 held-out reports, 94 repositories, scored once: a function the fix changed is first in 47.9%, in the first five in 73.2%, recall@20 73.3%; before 16.5%, 42.5%, 50.2%.
Against SweRankEmbed-Small, run on 213 of them: hit@1 +18.8 points [+13.0, +24.9], hit@5 +15.5 [+10.6, +20.5], recall@20 +12.7 [+8.2, +17.5].
SWE-bench Lite, all functions in the first ten: 66.1%, that model's published 74.5%: behind. Loc-Bench 59.7% to 58.6%: level.
Targets missed (60%, 85%, 90%). Call relations did not improve the held-out order. Answers to reports: median 25 ms, 9 before.
Not shown: SpIDER with its paid judge or the larger rerankers under the same conditions, that agents fix more, accuracy or speed on Windows.
[Protocol, public benchmarks and limits](../validation/results/20261225-function-localization/NOTE.md).

## Lines shown under a token budget — 2026-12-25

Semble's own benchmark was reproduced within 0.002, then scored on 42 held-out repositories (832 questions). Recall at 500 / 1,000 / 2,000 / 4,000
tokens: Codaris with the model 0.931 / 0.971 / 0.983 / 0.983, before 0.886 / 0.958 / 0.975 / 0.976, Semble 0.834 / 0.910 / 0.958 / 0.982. Ahead of Semble
at the first three (+0.097 [+0.056, +0.144], +0.061 [+0.029, +0.103], +0.025 [+0.001, +0.054]), level at 4,000. Labels are whole files, so
showing less of each one is rewarded: Semble's chunks cut to three lines score 0.983 / 0.988 / 0.991 / 0.991.
140 fresh issue reports (SWE-Explore, scored once), 2,000 tokens: line precision 0.705, 0.294 before, Semble 0.250; recall 0.141, 0.040, 0.032. Printing the
best ranked file from the top scores higher on both (0.770, 0.226) and shows half as many needed files (0.307 against 0.632).
Not shown: that lines inside a file are chosen better than by reading from the top, that agents fix more, or any of these numbers on Windows.
[Protocol, controls and limits](../validation/results/20261225-region-budget/NOTE.md).

## Whole issue reports — 2026-12-25

237 reports from 32 repositories never used for fitting (SWE-Explore, split frozen by hash, scored once). A file the fix changed
comes first in 53.6% without the model and 54.4% with it; 44.3% before this change, Semble 0.9.2 38.4%. Against Semble +15.2 points
[+8.3, +22.4], against the previous Codaris +9.3 [+3.1, +16.2]. Among the first five: 83.5%, 66.2%, 63.7%.
Precision of the shown lines fell from 0.312 to 0.266. Short questions rank exactly as before (3,753 answers).
Not shown: that an agent fixes more, or that the model helps here (+0.8 points, within chance).
[Protocol, rejected ideas and limits](../validation/results/20261225-issue-reports/NOTE.md).

## Agent wording, learned signals and speed — 2026-12-25

Same 42 repositories, scored a second time after a ranker change. NDCG@10 on the published questions: 0.897 with
the model, 0.878 without, Semble 0.865 (+0.032 [+0.012, +0.054]; +0.013 [−0.009, +0.036]). On the same questions reworded
as agent requests by held-out templates: 0.887, 0.868, Semble 0.814 (+0.073 [+0.049, +0.098]; +0.054 [+0.028, +0.082]).
120 issue titles and 109 commit subjects: level with Semble. Median answer 6.1 ms (17.9 ms before), Semble 2.2 ms.
Not shown: recorded agent requests, agent task success.
[Protocol and limits](../validation/results/20261225-round2/NOTE.md).

## Ranking against Semble, first run — 2026-12-25

Semble's public benchmark, 42 repositories (832 questions) held out by a hash rule frozen before
scoring, run once. NDCG@10: Codaris with its optional model 0.895, without 0.873, Semble 0.9.2 0.865.
Difference with the model +0.030 (95% interval +0.009 to +0.052, repositories resampled); without it
+0.008 (−0.012 to +0.031), which is level. Recall@10 is level. Exact-symbol questions lean to Semble
(0.942 against 0.965, within chance). Semble is about eight times faster per question.
120 real issues: Codaris with the model leads at every cut-off, within chance.
Not shown: agent task success, other rivals rerun on the same split, SWE-bench.
[Protocol and limits](../validation/results/20261225-semble-heldout/NOTE.md).

## Context locality checkpoint — 2026-10-29

Complete basename-word evidence and five-line query coverage improve 65 reused
real issues at the same 1,200-token rendered budget: hit@1 40.0% -> 44.62%, gold
recall@10 79.23% -> 80.77%, MRR 0.543 -> 0.579. Dev hit@1 37.84% -> 43.24%,
recall unchanged; test aggregate hit@1 42.86% -> 46.43%, recall 82.14% -> 85.71%.
The candidate is frozen before the test aggregate, but that split was exposed
by previous studies and is not a new holdout. First-gold ranks improve on six
tasks, worsen on six and tie on 53. Targets 60% / 90% remain unmet.

Native stable/MSRV pass 188 Rust tests; 49 offline Python tests, 29 security
checks, six real compiler fixtures, 115 unchanged navigation hit lists and 460
budget reports with zero overruns pass. Overall CLI p95 slightly increases
(241.9 -> 245.5 ms); overlapping deterministic checks prevent a speed claim.
One incomplete security invocation with an absent corpus root is retained
separately from the complete successful rerun.
[Results and gates](../validation/results/20261029-locality-final/verification.json),
[competitive gaps and next gates](engineering/COMPETITIVE_GAPS_20261029.md).

The renewed live campaign completes all six authorized subscription starts:
Codaris, Graphify and codebase-memory each pass 2/2 native host regressions.
Codaris total tokens are 494,954, Graphify 723,857 and codebase-memory 419,689.
Codaris uses 31.6% fewer than Graphify but 17.9% more than codebase-memory;
model wall time is 80.951 / 71.073 / 70.904 seconds respectively. Codaris setup
is lower (17.828 / 29.736 / 29.708 seconds), with SCIP deliberately not prepared.
This trades away the imported semantic snapshot in this campaign. One repetition
on reused public tasks cannot establish general superiority, reliability or cost.
The earlier timeout remains unchanged and unexplained.
[New live study and six published patches](../validation/results/20261029-locality-bugfix-live/NOTE.md).

## Earlier semantic position checkpoint — 2026-10-28

That source checkpoint passed 186 native Windows Rust tests on stable and MSRV 1.85,
46 offline Python tests, 29 black-box security checks and 115 unchanged navigation
hit-list controls. Six hand-labelled cases generated by a real rust-analyzer
SCIP export resolve to the expected definitions through both CLI and MCP: alias,
shadowed receiver, outer receiver, generic trait declaration, function alias and
local closure. These are authored regression fixtures, not a broad semantic
accuracy study or competitor win.
[Compiler-backed evidence](../validation/results/20261028-semantic-position-final/results.json),
[security](../validation/results/20261028-semantic-security/security.json).

The fresh subscription bugfix campaign uses source edits in native MXC and
independent Windows host regression grading. Model-side private-temp/MSVC linking
is unsupported in this environment and is not labelled a passing model-run test.
Earlier blocked starts below remain historical and excluded.

The completed primary live study has Codaris **1/2**, Graphify **2/2** and
codebase-memory **2/2**; Codaris's second arm times out after 300 seconds with no
patch and missing final usage. On the single complete matched task Codaris uses
33.6% / 43.9% fewer total input+output tokens than Graphify / codebase-memory,
respectively, but is slower. A separately approved diagnostic retry passes in
34.1 seconds and remains outside primary scoring. The original timeout's cause
is undetermined; no two-task token ranking or general superiority follows.
[Primary study and published patches](../validation/results/20261028-semantic-bugfix-live/NOTE.md),
[separate diagnostic](../validation/results/20261028-semantic-bugfix-diagnostic/NOTE.md).

## Earlier quality checkpoint — 2026-10-28

That source checkpoint passed 167 Rust tests on native Windows stable and MSRV 1.85.0,
plus 42 offline Python tests, 29 security checks, 199/199 coverage claims and
960 rendered-budget checks with zero overruns.
The 115-query navigation regression preserves the previous source-hit lists and
all compact roundtrips. On 65 reused real issues, hit@1 improves from 30.8% to
40.0%, and gold recall@10 from 66.2% to 79.2%; the 60% / 90% targets are unmet.
Rust call precision improves conditionally, while confident-site recall drops
sharply. These tradeoffs prevent a blanket quality or competitor-superiority claim.
The new bugfix pilot has **zero evaluable trials**: five starts were consumed by
an execution-permission failure, then stopped. The user declined new sessions;
there is no new live bugfix or token-efficiency result.
[Full paired results, coverage losses and verification](engineering/QUALITY_TARGETS_20261028.md).

The sections below retain earlier measurements on their dated binaries. The
previous preview packages do not contain the new context engine.

Historical CI (all green for PR #34, run 40342169198): fmt, Clippy
`-D warnings`, all tests on Windows latest, Windows Server 2022 and Rust 1.85
(MSRV), release build, RustSec audit, `cargo deny` license/source policy, and
the offline harnesses (security, hardening, cloud-only placeholders, SMB,
plugin, live-gate).

Verdicts:
- **Proven**: measured on held-out data or against an independent oracle, frozen before the run.
- **Supported**: measured, but only on development data, a single model, or small n.
- **Not proven**: measured, and the claim did not hold.
- **Not run**: no measurement.

## 2026-10-27 release-candidate verification

| Claim | Fresh evidence | Verdict |
|---|---|---|
| Compact output preserves evidence and reduces Codaris's output tokens | 115 exact roundtrips and unchanged source-hit lists vs pre-hardening binary; 369.01 → 263.83 mean tokens across all 115 (28.5% fewer); new 55 subset 312.96 → 222.07 (29.0% fewer) | Proven on these fixed navigation cases |
| New navigation comparison | New 55: file hit@1 Codaris 54/55, codebase 47/55, Graphify 48/55; definition span@1 54/55, 40/55, 42/55 | Supported within author-created, four-language golden |
| Codaris is the smallest response | New 55 aggregate: compact 222.07, codebase tree 240.31, Graphify raw 2663.47; all-115 margin over codebase only 0.95% | Supported on these aggregates; codebase is smaller on three of four corpora and historical 60 controls |
| Real Codex subscription navigation | Six valid sessions, two tasks per tool, all correct. Total input+output: Codaris 149527, Graphify 217280, codebase 592385; cache counts reported | Supported small pilot; no general savings or code-edit claim |
| Native Windows release checks | 153 Rust tests on stable/MSRV; 34 offline Python tests; fmt, Clippy, release build, RustSec; 29/29 quick black-box security checks; native installed Codex fixture and compact response, Claude strict plugin validator, package/privacy/overview harnesses | See `validation/results/20261027-performance-release/` for exact scope |

Native scaling against the previous MSVC build: 10k-file median initial index
49.01 → 10.21 s (4.80x),
three paired fresh-directory repetitions. One 100k-file candidate run takes
106.16 s; excess-file rollback preserves the old snapshot.
The wide-body workload falls 140.97 → 16.12 ms median with identical full
responses. These are synthetic local measurements, not competitor or arbitrary
project guarantees. [Methods and resource limits](engineering/RELEASE_CANDIDATE_HARDENING_20261027.md#native-scaling-and-query-work).

Methods, raw/visible output distinction and all losses:
[`20261027-performance-comparison`](../validation/results/20261027-performance-comparison/NOTE.md),
[`20261027-codex-live`](../validation/results/20261027-codex-live/NOTE.md).
The 115-query comparison contains 60 historical controls, not 115 new independent
queries. The final encoding reuses the preliminary evaluation set; it is a
regression confirmation rather than a second blind held-out study. The native MCP comparison improves the competitor baseline (anchored
exact symbols and codebase tree) and avoids Graphify CLI startup. It does not
retroactively replace the older study below.

Long-line credential redaction now runs before excerpt truncation. Exact-symbol
verification caps report `truncated` instead of suggesting exhaustive absence.
Source-hit equivalence does not remove the documented caps or create typed
cross-language call resolution. The release checklist and remaining limits are
in [the dated hardening report](engineering/RELEASE_CANDIDATE_HARDENING_20261027.md).

## Accuracy

| Claim | Number | Baseline | Evidence | Verdict |
|---|---|---|---|---|
| File retrieval (642 golden queries, 7 corpora) | R@1 0.984, MRR 0.991; held-out R@1 0.974 | start build R@1 0.695; `git grep` R@1 0.790 | `validation/FINAL_VALIDATION_REPORT.md` §1 | Proven (golden set written by the engine author) |
| Owner-qualified callers, ripgrep (rust-analyzer SCIP oracle, held-out split) | call precision **0.714**, site recall **0.981** | 0.523 / 0.957 | `validation/results/20261026-callsites-qualified-final/` | Proven |
| Owner-qualified callers, tokio (same) | call precision **0.567**, site recall **0.947** | 0.376 / 0.829 | same | Proven |
| Unqualified callers, tokio (dev split) | call precision 0.418 | 0.391 | same | Supported |
| Coverage line ("every code occurrence is shown") vs `git grep -w` | 279/279 names, 7 corpora | 268/279 at frozen main (A1) | same, `coverage/` | Proven |
| Issue localization (65 real fixed issues, frozen) | `codaris_context` hit@1 0.308, MRR 0.428, gold recall@10 0.662 | `git grep` words hit@1 0.062, MRR 0.253 | same, `localization/` | Proven better than `git grep`; hit@1 is still low |
| Definition lookup vs other tools (60 held-out queries, 4 corpora, same budget) | Codaris hit@1 58/60 (0.967), MRR 0.983, mean returned 418.55 tokens; Graphify (code-only) 39/60 (0.650) / 0.676 / 1,466.07 clipped visible tokens (1,919.10 actually returned); codebase-memory-mcp 38/60 (0.633) / 0.646 / 354.63 returned tokens | — | `validation/results/20261026-codex-comparison/` | Supported: more accurate than both; fewer tokens than Graphify but not codebase-memory-mcp, so the pre-registered "better on everything" gate failed. Golden set by the Codaris author; historical manifest lacks content/tool identity hashes |
| Intent router | dev 272/272; frozen held-out v2 **57/60** | v2 56/60 before the 2026-10-26 rules | `crates/codaris-index/src/router_heldout_v2.tsv` + test | Proven on v2. v1 (60/60) was tuned on and no longer counts as held out |

Known false negatives of the owner rules (seen on held-out data, not tuned
on): import aliases (`use … as …`), trait methods called through an
implementing type, and field-chain receivers in files that name only another
owner. Remaining router v2 misses: "remove", "consequences", "breaking".

## Token use with Claude Code

| Claim | Number | Evidence | Verdict |
|---|---|---|---|
| Navigation tasks (definitions, callers), held-out, Haiku 4.5 | **−23.7 %** tokens per session; 12/12 correct | Run 4, 108 sessions: `validation/campaigns/vnext/CLAUDE_AB_RESULTS.md` | Proven for one model and one task class |
| All 12 tasks, Haiku 4.5 | −15.9 %; 36/36 correct | same | Proven for one model |
| Concept questions, cross-file traces, code changes | confidence intervals include zero, or Codaris costs more | same | Not proven |
| Owner-rule build on task `t2` (tokio callers) | 4/4 correct; n = 2 per arm, one Codaris session never called Codaris | `validation/results/20261026T093056Z-6e0a1f6e209c/` | Supported (correctness only, no token claim) |
| Sonnet, Opus | — | — | Not run |
| Codex client (plugin loads, 8 tools, source-verified answer) | app-server native check PASS | `validation/results/20261026-codex-comparison/codex-native.json` | Proven (integration only) |
| Codex/Claude live comparison of three tools | Six of 12 authorized attempts started cumulatively: four invalid permission attempts, one valid correct Codaris answer, then Graphify exit 1 with no usage and a usage-limit stop; Claude blocked | same, `NOTE.md`, `live-results.json`; `live-invalid-permission-trials.json` is the overlapping four-attempt prefix | Not proven; incomplete usage cannot establish session-token totals or actual subscription billing |

`validation/FINAL_VALIDATION_REPORT.md` (2026-10-12) says token savings were
not demonstrated. That referred to the earlier 36-session study, where Codaris
was called in 3 of 18 sessions. Run 4 superseded it.

## Safety and reliability

| Claim | Evidence | Verdict |
|---|---|---|
| Live model tests bill only the subscription | `test_live_gate.py` (14 tests, in CI); canary session reported `apiKeySource: "none"` with the local proxy port closed (`validation/results/20261026-live-canary/`) | Proven |
| Removed or unreadable file text leaves the index and WAL | `removed_file_text_is_not_left_in_*`, `access_denied_file_is_removed_with_its_text`, `refresh_removes_access_denied_text_from_database_and_wal` | Proven |
| Index directory not readable by other local accounts | `index_directory_is_not_readable_by_other_local_accounts` | Proven (Windows) |
| MCP tool errors leak no local paths or engine text | `engine_errors_never_reach_tool_results` (mutation-checked) | Proven |
| Corrupt index fails closed | security suite: refused and preserved, rebuilt only after deletion | Proven |
| Threat model T1–T12 | `validation/campaigns/enterprise/THREAT_MODEL.md` | All PASS, except model obedience to injected text (T2) and unlisted secret shapes (T3) |
| Cloud-only OneDrive (Cloud Files) placeholders are never downloaded | real Cloud Files provider counting download requests: 3/3 downloaded before the fix, 0 after; a file made local is indexed, one sent back leaves the index (`validation/results/20261026-cloud-and-smb/`, in CI) | Proven |
| SMB network path | loopback `\\localhost\C$`: CLI index/search/context and MCP watcher (`examined: 0`) see edits, deletes and creates (same dir, in CI) | Proven for loopback SMB; a remote file server is not covered |
| Corrupt cache recovery | `codaris forget` deletes only this project's cache; then `codaris index` rebuilds (`hardening_offline.py`) | Proven |
| Cold index of VS Code 1.94 (6,877 files) | 14–16 s, from 251 s at start (`validation/campaigns/vnext/PERFORMANCE_RESULTS.md`) | Proven on this machine |

## Claude Code session hooks (opt-in prototype)

Live comparison of 2026-12-28 against the same sessions without hooks
([setup, numbers and limits](../validation/results/20261228-session-hooks/NOTE.md)).

- Tool calls fell by 20 to 32 percent; correct answers did not fall (run 3 talks
  204/204 with and without hooks).
- Money did not: in one-question sessions the cost rose by about 55 percent. In longer
  conversations the change ran from +6 to +50 percent in run 3 and was +9 percent in a
  repeat of five projects, with intervals that include zero for some.
- Time changed little. The hooks are therefore offered for fewer exploratory steps, not
  as a saving.
- Large projects (django, cargo, scikit-learn) first gained little; after the map was changed to
  name their folders, tool calls were 37 percent below no hooks [15 to 67], with 142 of 144
  answers right against 141. Cost was 16 percent lower, an interval that includes zero.
  On hono the hooks saved nothing and cost more
  ([numbers](../validation/results/20261228-hooks-large-projects/NOTE.md)).
- Ordinary prompts that name no code got needless context in 8 of 100 fresh cases, now 2.
- Tasks were written by the feature's author, on Linux,
  without the Codaris MCP server.

## Not done

- Typed relationships beyond TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby. The first three are bound to definitions and were checked against compilers on 32 held-out
  repositories ([results](../validation/results/20261225-semantic-relations/NOTE.md)); the others were checked against rust-analyzer, gopls, javac, Roslyn and clang
  ([BENCHMARKS](BENCHMARKS.md)). `codaris_investigate` follows only calls in them.
- Windows 10, and a remote (non-loopback) SMB file server.
- Authenticode signing (no certificate was purchased).
- Token savings for non-navigation tasks and for models other than Haiku.
- How often the model adopts Codaris at scale (needs many live sessions).

## Are we on track?

Earlier accuracy work and its frozen measurements are recorded above. The new
context engine improves issue retrieval and precision, but reduces confident
call coverage; it has not passed the full quality targets. Safety blockers A11 and A12 from the enterprise
campaign are closed. Live tests now run on the subscription only. A real
enterprise bug (indexing a OneDrive folder downloaded every cloud-only file)
was found and fixed with a regression check in CI, and SMB paths are covered.
Against two other code-navigation tools, Codaris is the most accurate on
definition lookup but not the cheapest in tokens. Open release
blockers are the "Not done" list above. `ENTERPRISE_READY` stays false until
signing and the typed graph exist.
