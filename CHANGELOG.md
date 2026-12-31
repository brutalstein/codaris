# Changelog

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions
follow [Semantic Versioning](https://semver.org/); before 1.0, a minor version
may change CLI output, MCP tool output and the index schema. An index written
by a newer Codaris is refused, not misread; `codaris forget` rebuilds it.
Measured claims and their limits are listed in [docs/EVIDENCE.md](docs/EVIDENCE.md).

## [Unreleased]

### Added

- **PHP, Kotlin and Ruby**: definitions, `codaris trace`, `codaris_trace` and file impact, bound from source without a build; Kotlin and Java name each other.
  F1, call by call: PHP 98.8–99.9 (PHPStan), Kotlin 96.7–99.5 (Kotlin compiler), Ruby 83.0–97.3 (Ruby itself, while the projects' tests run), 19 projects.
  On a project not seen before the first run gave 97.7–100, 85.2–98.5 and 77.7–93.8: [note](validation/results/20261230-language-engines/NOTE.md).

- `codaris architecture` and the project map link the files of Go, Java, Kotlin, C#, C, C++, PHP and Ruby too, by the names a file writes. Of the files
  a compiler sees a file call into, the map shows 70–98 % for Java, 93–97 % for Kotlin, 57–85 % for C#, 79–88 % for PHP, 46–61 % for Ruby.
- `codaris context` tells callers apart by the type a call is made on in every bound language, not in Rust and Go only.

### Changed

- The files of a report are ordered by what they and their likeliest functions say, learned from real issues in eleven languages. On 846 issues of 66 other
  projects `codaris context` puts a changed file first in 70.9 % (66.2 % before), at the same speed.
- Questions of one line use half of that order: a changed file first for 56.6 % of 549 issue titles (53.2 % before), Semble's development questions level.
- An answer can show up to four places of one file, chosen by the likeliest functions. Within 1,000 tokens it shows a line that the fix changed for 43 %
  of 195 issues (40 % before), and for 37 % when only the title is asked (30 % before).
- An edit is known the moment after it was made: a question that came sooner than the system reported a change could be
  answered from the old state. Codaris now waits for its own mark (a file beside the index, never in the project).
- Packed files no longer hold up a project: one file with everything on a line took up to 48 s and could end the whole
  indexing; a parser that reads a file over and over is now stopped by a count of bytes and only the text is kept.
- "Callers of" a name that is defined many times looks at each place once, not once for each definition.
- A damaged index is told with what to do about it, wherever it is noticed, in the terminal and to the agent.
- `validation/harness/robustness.py` runs in CI on Windows, macOS and Linux: damaged input, edits, branch switches, kills while
  indexing, six clients, every budget, no room, a damaged index.
- The functions of a report are read on all cores and with fewer look-ups: 109 ms instead of 235 on redis, same answers.
- Languages stand in one table with a grammar module and an engine to each; a new one is a module and two lines.
- Calls inside Java lambdas get the same answer on every run.

## [0.5.0] — 2026-12-30

An index that no longer breaks, projects found when the client starts Codaris elsewhere, and call tracing for Java, C#, C and C++.
Numbers and how they were made: [open-projects note](validation/results/20261230-open-projects/NOTE.md).

### Fixed

- **Damaged index after edits (affects 0.4.0).** Switching branches or editing many files could end in "database disk image is malformed" and empty answers. The
  cause is the `secure-delete` option of SQLite's FTS5; it is off now. In a run over 15 commits of `fmt` the old index was whole at 2, the new one at all.
  An old index is rebuilt once, by itself, on first use. Single words of edited text can stay in the full-text index a little longer;
  [SECURITY.md](SECURITY.md) says how long.
- **"It does not see my project" (Antigravity and other clients).** Clients that start MCP servers in the home folder or `/` made Codaris look there. The project now
  comes from `--project <folder>`, the tool call, the folders the client reports, or the folder it was started in, in that order; where none says it, the
  answer does. New: `codaris mcp-config antigravity` prints the settings.
- **Newest MCP protocol mode.** `tools/list` lacked fields that strict clients require, so the official Python client refused the server.
- **Long source files were left out without a word.** The limit was 512 KiB; it is 2 MiB for source code now (data and packed bundles keep the old one). `httplib.h` alone
  was the answer to 14 of 15 issues that could not be answered.
- C and C++ outlines miss far less behind macros, `#if` branches and `typedef`; macros with arguments are symbols.

### Added

- **`codaris trace`, `codaris_trace` and file impact for Java, C#, C and C++**, bound from source without a build. F1 against javac, Roslyn and clang, call by call: Java
  98.9–99.8, C# 96.8–98.4, C 98.9–99.4, C++ 92.2–98.7 on 15 projects. On projects nobody tuned on, C++ began anywhere between 41 and 99.
- One of several overloads that the arguments do not settle is `possible`, not `inferred`.

### Measured

- 351 real issues of 24 open projects, files to change: `locate` names one first in 67.2% (63.2% before; plain BM25 36.8%) and among ten in 92.6% (86.0%).
  C++ gains most, Java, C#, Rust, TypeScript and JavaScript stay where they were.

### Also in this release

- **Milestone 1 — Verified Windows filesystem freshness fast path (`codaris-core`, `codaris-index`, `codaris-watch`):**
  - Added a narrow audited `kernel32.dll` wrapper (`crates/codaris-core/src/win_meta.rs`) that gates local fixed NTFS/ReFS volumes and queries live handle-based `ChangeTime`, `LastWriteTime`, `FileSize`, `VolumeSerialNumber`, `FileId`, `FileAttributes`, and `NumberOfLinks == 1` (`FileBasicInfo` + `GetFileInformationByHandle` on NTFS; `FileStandardInfo` + `FileIdInfo` on ReFS), keeping `#![forbid(unsafe_code)]` on all other crates and falling back to full BLAKE3 hashing on SMB/UNC, FAT32/exFAT, removable/remote drives, hard links, and racy/unreliable metadata.
  - Added additive schema-compatible `file_identity` storage (keeping `LEXICAL_SCHEMA = 5`), pipelined unchanged verification in the parallel walk, `ReconcileMode::{Auto, AlwaysHash}` differential testing, comprehensive deterministic freshness regression tests (`freshness_regression.rs`, `freshness_relations.rs`, `codaris-watch`), and a portable black-box freshness validator (`validation/harness/verify_freshness.py`).
  - Measured on a Windows 11 NTFS host across 3 clean pinned builds (`v0.4.0` `7ef9e9b`, conservative `baseline` `04aa12e`, `candidate` `83de4f8`) and 30 counterbalanced pairs on the primary 10,000-file workload: unchanged reconciliation dropped from **434.4 ms** to **275.9 ms** (**`-158.5 ms` / `-36.49%`**, bootstrap 95% CI **`[-162.8, -154.3] ms`**, `0` files read / `0` bytes hashed; `v0.4.0` fails the restored-mtime probe while `candidate` passes 8/8 checks; see [`validation/results/20261229-milestone1-windows-freshness/REPORT.md`](validation/results/20261229-milestone1-windows-freshness/REPORT.md)).

- Consolidate the later Rust resolver branch: bounded local macro value-type inference, recovery around malformed macro arguments, generic conversion discrimination, tuple arity, and await/IntoFuture inference.
- Preserve the later Linux retrieval and Rust/Go trace results as separate historical artifacts, not as measurements of this combined engine.
- Port the Windows package import-table check and isolated Codex test fixture from the older portability branch.
- Make the restored-mtime regression exercise timestamps outside the old two-second guard.

- Extend manifest-backed Rust/Go caller context to use the source binder; unknown matches remain possible.
- Extend explicit-endpoint investigations to bounded Rust/Go call paths, with incomplete results clearly marked.
- Verify trace endpoints and discard a stale path as a whole. Disable timestamp-only scan skipping on platforms without a reliable change time (including Windows); this trades speed for freshness.
- Benchmark results from before this release are historical; its own measurements are the ones named at the top.

- `codaris trace`, `codaris_trace` and file impact answer for Rust and Go. Calls are bound from modules, packages, impls, interfaces and local types in the
  current source; a call on an unknown receiver is `unresolved`, never matched by name. On four repositories kept apart, against rust-analyzer and gopls:
  callers F1 0.955 at precision 1.000 (0 before), level with the best of six other tools; callees and Rust alone are still behind the best one
  ([numbers](docs/BENCHMARKS.md)). The initial benchmarked change did not integrate `codaris investigate` or `codaris context`; the unbenchmarked follow-up above adds limited support.

## [0.4.0] — 2026-12-29

Independent multi-competitor benchmark campaign and targeted engine upgrades across search latency, retrieval accuracy, token-budget context packing, semantic graph tail latency, and file-level architecture cycles.

### Benchmark-driven engine upgrades (`v0.3.0` → `v0.4.0` on 6 pinned independent OSS repos)
- **Warm MCP & cold CLI search acceleration (`codaris-index`):**
  - Eliminated per-line `Vec<String>` allocations on `snake_case`/phrase queries in `search_in_db()`, reused a single `folded_body` buffer, added early-exit line scanning, deferred 15-regex `redact_secrets()` until after sorting on the winning BLAKE3-verified live hits only, and checked `seen_paths` before body reads.
  - Bumped lexical schema to v5 (`LEXICAL_SCHEMA = 5`) with `(mtime_sec, mtime_nsec, ctime_sec, ctime_nsec)` stat-cache + 2-second racy-git guard, switched `synchronize_once()` to parallel directory walking (`WalkBuilder::build_parallel()`) with a single persistent `std::thread::scope` worker pool, added zero-allocation `has_camel_boundary()` precheck in `identifier_terms()`, reused `cached_connect()` in `synchronize_into()`, and avoided opening SQLite in `embed()` when no dense model is installed.
  - Measured on 90 mined symbols across 6 independent repos: warm MCP `codaris_search` p50 **`13.16 → 4.38 ms`** (**3.0× faster**, surpassing `Semble 0.9.2` `6.03 ms` pooled) and p99 **`48.76 → 13.95 ms`** (**3.5×**); warm `codaris_find_symbol` p50 `0.61 → 0.48 ms` / p99 `3.95 → 1.46 ms`; warm `codaris_rank` p50 `10.30 → 8.00 ms`; cold CLI `codaris search` p95 **`635.4 → 178.8 ms`** (**3.55×**; `fastapi` `607.6 → 170.2 ms`); `fastapi` cold index `5.97 → 3.95 s` (**1.51×**).
- **Bug-report routing, barrel-folder ranking & token-budget context packing (`codaris-index`):**
  - Scoped `router.rs` intent classification on long multi-sentence prompts (`> 14` words) to the opening sentence, gated backtick-triggered `tests` intent to short queries (`<= 12` words), moved `"depend"` out of `CALLER_STEMS` so noun `"dependencies"` does not trigger `"callers"`, and skipped multi-word backtick spans in `identifiers()`.
  - Added barrel-folder effective stem resolution (`index`, `mod`, `__init__`, `package-info`) for non-generic parent directories in `ranker.rs` and `report.rs`, and replaced raw `squashed_task.contains(&key)` with word-boundary-aligned whole-token & 2–3-gram matching (preventing camelCase false matches such as `request.ts` inside `rewriteRequestPath`, while enabling 3-char standalone stems like `jwk`/`ssg`).
  - Rebalanced `context::concept()` allocation (`certain = 3/4/6`, budget-scaled `max_open = 8..24` and `discovery`, removed SWE-bench `first_test` `+2.934` boost from `concept()`, lowered `regions::FLOOR` `0.2 → 0.10`, tightened heading slack `+16 → +8`, skipped `declared()`/`sites_of()` fallback on `definition` reports).
  - Measured on 180 real unseen git commits (0 filenames, purely lexical): full-report `codaris_context` Hit@1 **`63.3% → 68.3%`** (`+6.1 pp` over hybrid neural `Semble 0.9.2`), MRR@10 **`0.7206 → 0.7610`** (`+4.45 pp` over `Semble`), p95 **`284.5 → 113.0 ms`**; short-query `codaris_context` Hit@1 `55.0% → 56.7%` / MRR `0.6640 → 0.6742` (#1 across all metrics). On 75 real commits × 4 budgets: `codaris_context` now leads `Semble` on Hunk Recall at 500, 1,000, and 2,000 tokens (`0.223 vs 0.191` @ 1k, `0.261 vs 0.253` @ 2k), increases Target-File Line Precision by **1.5×–4.7×** (`0.116 → 0.550` @ 2k), and beats both `head-1` and `Semble` on single-file commits @ 2,000 tokens (`0.289` vs `0.210` / `0.263`; honest tradeoff: deeper top-file packing lowered File Recall `0.835 → 0.602` @ 2k and 4k Hunk Recall `0.347 → 0.332`).
- **Semantic graph accuracy, overload canonicalization & p95 latency (`codaris-semantics`, `codaris-relations`, `codaris-index`):**
  - Routed `codaris_trace(path)` through forward `Walker::connect` (replacing unbounded backward BFS `Program::reach`), pushed `UsesKind::{All, CallsOnly, ImplementationsOnly}` + `Sym` (`u32`) matching + `own_files`/`alias_files` separation into `Program::uses_filtered` & `Program::linked`, recorded heavy inner exhausted asks in `infer.rs`, pre-filtered supported extensions in SQLite before `instr(docs.body, ?)` + memoized `Indexed::containing()`, raised `MAX_HELD` `24 → 96 MB`, switched `Program::line()` to O(1) `f.lines` slicing, hoisted `project.canonicalize()` out of `trace::live()`, and canonicalized `Program::whole()` to prefer the overload with `has_body == true`.
  - Measured against `TypeScript 7.1.2` & `Pyright 1.1.414` oracles (5 repos, 200 targets, 411 edges, 125 chains): pooled Caller F1 **`97.2% → 98.2%`** (`+10.0 pp` over #2 `Repowise`), pooled Multi-Hop **`94.4/95.2% → 97.6%`** (`122/125`, `xstate` `80/84% → 96.0%`), **`0.0%` false completeness (`0/125`)**, median repo p50 **`3.56 → 2.01 ms`**, max repo p95 **`534.2 → 95.8 ms`** (**5.57× faster**).
- **Intra-component file-level SCC cycles in `codaris_architecture` (`codaris-index`):**
  - Replaced O(V·(V+E)) `circles()` with iterative O(V+E) Tarjan's SCC and exposed live-verified `file_cycles` and `file_edges` additively in JSON and compact `## Worth knowing` text output.
- **Documentation & independent benchmark harness:**
  - Added [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md), 4 reproducible independent competitor harnesses (`validation/harness/bench_indep_{speed,retrieval,semantic,context_arch}.py`), paired `v0.3.0` vs `v0.4.0` raw JSON artifacts (`validation/results/20261229-independent-competitors/`), and programmatic light/dark SVG charts (`docs/assets/benchmark-independent-*-{light,dark}.svg`).

## [0.3.0] — 2026-12-28

Production engine performance, semantic accuracy/completeness fixes, and global packaging release.

### Engine performance & watcher architecture
- **All 14 DB-backed MCP tools routed through warm watcher sessions (`codaris-mcp`, `codaris-watch`, `codaris-relations`, `codaris-index`):** `codaris_overview`, `codaris_rank`, `codaris_benchmark`, `codaris_impact`, `codaris_blast_radius`, `codaris_graph_symbol`, and `codaris_refresh_semantic` now reuse `SessionBackend::warm(root)` + `*_in_db` + `cached_connect` instead of triggering full workspace rescans on every call. Guarded `codaris-relations` schema DDL behind `user_version < RELATIONS_SCHEMA` so reads never acquire a `BEGIN IMMEDIATE` write lock.
  - Measured p50 speedups on 5,000-file polyglot repo (native Windows x64): `codaris_refresh_semantic` `267.3 -> 1.66 ms` (**161×**), `codaris_graph_symbol` `250.5 -> 1.82 ms` (**138×**), `codaris_overview` `261.8 -> 4.55 ms` (**58×**), `codaris_benchmark` `261.8 -> 10.17 ms` (**26×**), `codaris_rank` `260.8 -> 11.92 ms` (**22×**), `codaris_blast_radius`/`codaris_impact` `286–292 -> 23.5–23.7 ms` (**12×**), `codaris_find_symbol` `1.27 -> 0.47 ms` (**2.7×**), `codaris_symbols` `1.37 -> 0.62 ms` (**2.2×**).
- **Cached architecture graph + parallel cold import parsing (`codaris-index::architecture`):** Bounded LRU cache keyed by `(DbIdentity, PRAGMA data_version, write_epoch)` with live per-request disk BLAKE3 verification intact; bulk SQLite body read + `std::thread::scope` parallel import parsing on cold builds. Warm `codaris_architecture` overview dropped from `55.48 -> 0.75 ms` (**74.0×**) and word queries from `80.58 -> 14.80 ms` (**5.4×**).
- **Parallel cold/batch indexing (`codaris-syntax::Analyzer`, `codaris-index`):** Reusable per-thread Tree-sitter parsers, parallel file read + BLAKE3 + AST analysis + `identifier_terms` + in-memory `Summary` computation across `std::thread::scope` into a single atomic SQLite write transaction (eliminating the post-commit full read-back pass), plus fast ASCII `camel_parts`, `PRAGMA synchronous=NORMAL`, `temp_store=MEMORY`, and `cache_size=-32768`.
  - Cold indexing sped up **1.79×** on the real `codaris` repo (`2.50 -> 1.39 s`) and **1.46×–1.74×** across 1k/5k/10k polyglot repos (`15.76 -> 10.77 s` at 10k; honest tradeoff: 10k cold peak RSS rose `32.4 -> 49.7 MB` from the 32 MiB SQLite cache).
- **Zero-score-change ranker/dense hot-loop wins:** Eliminated duplicate report parsing, combined candidate `files`+`summaries` `LEFT JOIN`, removed per-passage `Vec` allocations, reused file bodies between `functions.rs` and `closer.rs`, and added fixed-size `[u8; ROW]` `cosine()` + branchless top-4 insertion in `dense.rs`.
- **Modularized `crates/codaris-index/src/context.rs`** (4,396 lines) cleanly into `context/{mod,router,lexer,render}.rs` with zero API changes.

### Semantic accuracy, completeness & tail-latency fixes (`codaris-semantics`, `codaris-relations`)
- **Fixed multi-hop false-completeness bug:** Tracked unresolved/dynamic calls, unresolved `Via::Passes` references, unresolved `Via::Extends` bases, and reached syntax-error files (`opaque_steps`, `parse_errors`), fixed stage `spent |= reached.capped` accumulation, and matched `.py/.pyi` and `.js/.d.ts` stub twins in `Walker::connect`. Missing paths blocked by unknown receivers or dynamic callbacks are now honestly marked incomplete (`searched_every_known_step: false`).
- **Fixed possible dispatch recall gaps:** Class-hierarchy-driven `replacing()` for high-frequency method names (>300 files such as `set`/`read`/`close`), `overridden()` traversing `implements` through abstract ancestor classes, and `.py`/`.pyi` stub twin matching.
- **Fixed TypeScript & Python resolution gaps:** `.d.ts` callable constant declarations (`export declare const fn: FnType`) beside `.js` with NodeNext `.js -> .d.ts` priority, multi-level unbuilt workspace paths (`dist/esm/types`, `esm5`/`esm2015`/`fesm2022`), dead `continue -> break` in `source_of_built()`, and sibling Python monorepo packages discovered from nested `pyproject.toml`/`setup.cfg`/`setup.py`.
- **Semantic tail latency:** FTS5 pre-filtered `scan_ambient()` (`containing("declare")` union `*.d.ts`), thread-local reusable Tree-sitter parsers, exhausted top-level `Ask` memoization, bounded retry budget in `resolve::answer`, bounded 3-project semantic engine LRU pool, and bounded plain-word seed expansion in `investigate::around`. Cold first TS query improved `89.95 -> 39.62 ms` (**2.27×**) and post-edit TS query `71.32 -> 22.81 ms` (**3.13×**); targeted semantic regression suite rose from **4/11 to 11/11**.

### CLI, global packaging, CI & benchmarks
- Added `codaris doctor --json`, `codaris status --json` (with OS-normalized paths and index byte size), `codaris completions <bash|zsh|fish|powershell>`, and `-V`.
- Added deterministic timestamps/uid/gid and `--verify` archive checks to `scripts/package-release.py`, atomic swap + TLS 1.2 + retry + ARM64 x64-emulation fallback to `scripts/install.ps1`, retry/TLS flags to `scripts/install.sh`, Homebrew formula (`packaging/homebrew/codaris.rb`), Scoop manifest (`packaging/scoop/codaris.json`), and `[package.metadata.binstall]`.
- Added offline cross-platform production benchmark suite (`validation/harness/production_bench.py`) and paired native Windows x64 results (`validation/results/20261228-production-benchmarks/`).
- Upgraded CI to verify packaged archives on all 3 OSes, attest Claude plugin bundles, and run `section5_stress.py` across Windows, macOS, and Linux.

## [0.2.0] — 2026-12-28

First cross-platform release (Windows, macOS, Linux).

### Cross-platform support, architecture hardening & release packaging (2026-12-28)
- Full **macOS (arm64 & x64)** and **Linux (x64 & arm64)** compatibility alongside **Windows (x64)**:
  - New `codaris-core::platform` module for OS-native state directories (`%LOCALAPPDATA%\Codaris`, `~/Library/Application Support/Codaris`, `~/.local/share/Codaris`, `CODARIS_STATE_DIR`), Unix `0700`/`0600` index storage permissions, macOS APFS `SF_DATALESS`/`.icloud` placeholder exclusion, and cross-platform executable discovery.
  - Linux `codaris-watch` uses non-recursive directory watches skipping excluded trees (`target`, `node_modules`, `.venv`, etc.) to prevent exhausting `inotify` limits.
  - Safe bounded worker stack cascade in `codaris-index::semantic` for constrained Linux/macOS environments; cross-platform asset/model/plugin lookup (`../share/codaris/`).
  - Cross-platform plugins (`plugin/scripts/start-mcp.sh`, `plugin/scripts/install-codex.sh`), one-line installers (`scripts/install.sh`, `scripts/install.ps1`), deterministic packager (`scripts/package-release.py`), multi-target `deny.toml`, and 3-OS GitHub Actions CI & Release pipeline.
- Modularized `codaris-mcp` (`transport`, `schema`, `tools`, `lib`), unified protocol-version enforcement across all 15 tools, bounded watched session pool, and fixed `saved_repository` notification/canonicalize edge cases and argument validation consistency.
- Fixed bounded + inode-validated SQLite connection pooling in `codaris-index`, canonicalized `storage_dir()` keys to prevent macOS `/var` vs `/private/var` split-brain databases, fixed duplicate path normalization in SCIP/LSP importers, added missing `is_disallowed_project_path`/`is_cloud_only` checks to `codaris-syntax::inspect_file`, and verified all hop endpoint paths in `codaris-relations::investigate`.
- Centralized `[workspace.dependencies]` in root `Cargo.toml`, removed unused crate dependencies, moved router testdata out of `src/`, and removed leftover scratch files and personal machine paths.

### Robustness (2026-12-28)
- Fixed: a C or C++ file with thousands of nested declarators (`((((f))))`, `****f`) ended the process with a stack overflow, so the project could not be indexed at all.
- Fixed: one folder without read access made every query of the project fail. It is now skipped and counted, and its text leaves the index until it can be read again.
- Fixed: `"type": "function"` and similar fields were masked as a cloud credential. Only `"type": "service_account"` is.
- Fixed: the text of a private key was shown below its masked header. Its lines are now masked too. `id_ecdsa`, `id_dsa` and `*.ppk` files are never indexed.
- Fixed: a refused path given to `codaris_symbols` ended file watching for the rest of the session, so every later query scanned the whole project.
- A question that panics now gets an error answer; the MCP server keeps running. `codaris_symbols` no longer calls a file outside the index an unsupported language.

### Session hooks in large projects (2026-12-28)
- The session map of a project with more than 150 source files now also names its folders and files, not only the most imported ones. On django, cargo and scikit-learn: 30% fewer tool calls and 29% less cost than with the first map.
- A prompt's plain words count as code only where they are used as a name. Ordinary prompts no longer pull in unrelated code (25 of 150 before, 0 now), and short names such as "who calls compose" are found. [Numbers and limits](validation/results/20261228-hooks-large-projects/NOTE.md).

### Claude Code hooks, prototype (2026-12-28)
- New, off unless you register it: `codaris hook session-start` adds a code map built from import statements, `codaris hook prompt` the code a prompt names. `codaris hook settings` prints the block to add. The plugin itself registers no hooks.
- Measured in live sessions: 20 to 32% fewer tool calls with no fewer right answers, but no saving in money (about 55% more for a single question) and about the same time. [Method, numbers and limits](validation/results/20261228-session-hooks/NOTE.md).

### What a project is made of (2026-12-26)
- New: `codaris architecture` and the MCP tool `codaris_architecture` show a project's parts, their packages, purposes, interfaces and entry points, which part imports which with the line, and
  circles, for the whole project, one part or a question. Rust, TypeScript, JavaScript and Python; other languages get folders only. `codaris look` ends its map with it.
- 47 fresh projects: 99.5% of the dependencies right and 99.2% found (Rust 98.3% and 92.9%); 90.5% of the key facts of 426 questions named within 4,000 tokens, Graphify 59.8%, Codaris before 78.7%.
- Parts match the maintainers' components with a pair F1 of 75.9%: Graphify 10.9%, its clustering on Codaris's graph 40.0%, second-level folders 70.7%. The target of 85% was missed.
- `codaris overview` stays better for a bare list of packages in 1,000 tokens, `codaris context` as good for finding what a sentence is about.
- Fixed: `codaris investigate` could exceed its budget by a few tokens. Its `--json` now says `searched_every_known_step` instead of `complete`, and what a missing path means.
  [Method, tables and limits](validation/results/20261226-architecture/NOTE.md).

### How one definition leads to another (2026-12-26)
- New: `codaris investigate` and the MCP tool `codaris_investigate` show how two definitions in TypeScript, JavaScript or Python are connected: calls, base classes, methods that may
  replace the one called, and functions handed over, each step with its line. Without names it takes a question in plain words and guesses the ends.
- 840 compiler-made questions, 39 fresh repositories: 92.7% right, `codaris_trace path` 69.6%, Codegraph's graph 63.6%, Repowise's 62.9%. 99.7% of the steps are ones the compiler has.
- 117 questions in plain words at 2,000 tokens: 68.3% of the functions on the chain are shown, 9.7% with `codaris_context`; the whole chain in 32.5%.
- On SWE-QA, whose questions name what they are about, `codaris_context` stays better (48.9% to 38.2%). A missing path is not proof that there is none.
- Fixed: `codaris_trace path` printed unrelated callers as the path when its search hit a limit.
- Fixed: a Python field declared as a base class was read as the subclass first assigned to it. [Method, tables and limits](validation/results/20261226-multi-hop-investigation/NOTE.md).

### Better order of suspect functions, for less (2026-12-26)
- The 100 likeliest functions get a closer look: which part of the report meets their name, code, file and folders, and what kind of code they are. Callers and callees no longer
  change the order; they are still shown for the listed functions.
- On 232 fresh reports from 93 repositories a changed function comes first in 50.0%, 45.3% before; among the first five in 81.9%, 80.2% before, which is within chance.
  SweRankEmbed-Small, run on the same reports: 33.2% and 66.4%.
- The list in `codaris_context` ends where functions fall behind, and its header is shorter. Answers show as many needed lines as before the list was added, more at small budgets.
- Peak memory of the largest answers halved (84 to 40 MiB) and the slowest take a third less time. The median answer is not faster.
  [Method, tables and limits](validation/results/20261226-function-localization-2/NOTE.md).

### Functions a bug report points to (2026-12-25)
- New: `codaris locate` takes a bug report and lists the functions its fix most likely changes, each with lines, reasons and relations. `codaris_context` starts its answer to a
  pasted report with the same list. No language model is called.
- On 261 held-out reports from 94 repositories, scored once: a changed function comes first in 47.9% and is among the first five in 73.2%; 16.5% and 42.5% before.
- Against SweRankEmbed-Small on 213 of them: 47.4% to 28.6% first, 73.2% to 57.7% in the first five. On SWE-bench Lite it is behind that model's published numbers
  (66.1% to 74.5% at ten), and larger rerankers are further ahead. SpIDER was not run.
- Answers to reports take longer (median 25 ms, 9 before) and show fewer lines at small budgets, because the list takes up to 15%.
  [Method, tables and limits](validation/results/20261225-function-localization/NOTE.md).

### Who calls what, bound to the right definition (2026-12-25)
- New: `codaris trace` and the MCP tool `codaris_trace` list callers, callees, references, implementations, impact and call paths in TypeScript, JavaScript and
  Python. Each row has its line and says how it is known: `inferred`, `possible` or `unresolved`. No compiler or language server is needed.
- `codaris_context` uses the same analysis: calls that belong to a namesake are left out and counted.
- `codaris_impact` no longer needs an imported index in these languages.
- Two held-out sets, 32 repositories, against TypeScript and Pyright, precision / recall of caller-to-callee pairs: 99.7 / 98.0 on the first,
  92.7 / 90.5 on the second. Codegraph 94.8 / 87.2 and 93.6 / 83.4; Repowise 99.9 / 81.6 and 99.5 / 81.9.
- On the second set call-site precision as registered is only 69%, below both, mostly because of names TypeScript types as `any`; without judging those, 99%.
  TypeScript recall there is 82%.
- Codegraph answers faster (0.2 ms against 1.4 to 3.5 ms) and more shortly. [Method, both tables and limits](validation/results/20261225-semantic-relations/NOTE.md).
- Fixed: on Linux the watcher took its own reads for changes and scanned the project again and again.

### Lines chosen by evidence (2026-12-25)
- `codaris_context` no longer shows a fixed number of lines per file or keeps a place for a test. It spends the budget where it expects
  the most useful lines: one more file, or more of a likely file already open. File order is unchanged.
- Answers fit the budget they were given: 1 of 3,328 benchmark answers exceeds it, 453 before. The token estimate now counts
  words and punctuation, so `used_tokens` is higher than before for the same text.
- Held-out Semble benchmark, recall at 500 / 1,000 / 2,000 / 4,000 tokens with the model: 0.931 / 0.971 / 0.983 / 0.983; before 0.886 / 0.958 / 0.975 / 0.976;
  Semble 0.834 / 0.910 / 0.958 / 0.982. At 4,000 tokens the two are level, and Semble's chunks cut to three lines beat both.
- 140 fresh issue reports at 2,000 tokens: 70% of the shown lines are needed ones (29% before, Semble 25%) and 14% of the needed lines
  are shown (4%, 3%). At 1,000 tokens reports show fewer of the needed files than before (54%, 58%).
- Answers take 2 to 3 ms longer at the median. [Method, controls and limits](validation/results/20261225-region-budget/NOTE.md).

### Whole bug reports (2026-12-25)
- `codaris_context` reads a pasted issue report as a document: title, prose, code blocks, stack frames, file paths and links
  each count for what they are. Before, words such as "calls" or "test" inside a report sent it to the wrong kind of search.
- It answers with up to ten likely files and calls them suspects.
- On 237 reports from 32 repositories never used for fitting, scored once: a file the fix changed comes first in 53.6%
  (44.3% before, Semble 38.4%), and is among the first five in 83.5% (66.2%, 63.7%). With the model 54.4% and 85.2%.
- Short questions are untouched: 3,753 benchmark answers rank the same files in the same order as before.

### `codaris look` (2026-12-25)
- `codaris look https://github.com/owner/name` keeps a GitHub repository on this computer, indexed, with a map of its parts,
  central files and most used definitions. Later calls need no network. `--ref` picks a branch, tag or commit. `--update` and `--remove` do what they say, and
  refuse when you have edited the copy.
- MCP tools take `repo: "owner/name"` for a saved repository. The property only appears once something is saved.
- This is the only command that uses the network. It runs your own Git over HTTPS and nothing from the repository.

### Dependencies (2026-12-25)
- Bundled SQLite moves to 3.54.1 (`rusqlite` 0.41), which fixes RUSTSEC-2026-0459. The minimum Rust version
  is now 1.89, up from 1.85. Ranking is unchanged; the median question takes about 0.5 ms longer (FX-BM-026).
- `serde_json` 1.0.157 and `rustix` 1.1.7 fix RUSTSEC-2026-0649, -0650, -0659 and -0486.

### Plain-language ranking (2026-12-25)
- `codaris_context` and `codaris_rank` share a new ranker with fitted weights in place of the hand-tuned
  multipliers described below. On 42 benchmark repositories never used for fitting: NDCG@10 0.878 without a
  model, 0.897 with it, Semble 0.865.
- Instructions around a subject (`Find the code for X. I need to modify it, so list the files first.`, in English or
  Turkish) no longer take part in ranking. Plain questions and names are untouched.
- The ranker learns from the project while answering: files that define what the best matches use, or sit beside
  them, move up. It adds no file and stores nothing.
- Each file's words are counted once, when it is indexed. Median answer 17.9 ms to 6.1 ms on 21 repositories.
- `codaris_context` accepts tasks up to 8,000 bytes (was 1,000), and a long report that names an identifier is
  ranked as a report.
- Optional local embedding table in `codaris-model/`; checksum-pinned, never downloaded, not required.
- A question that mentions a type or the word "test" is ranked as a question. Tests are shown when asked for
  (`tests for ...`, `which tests ...`, or any test word beside quoted code). A bare name defined in several files
  lists those files in rank order.
- `codaris_rank` hits now carry `line`, `score`, `reason` and `excerpt`; `bm25_score` and `signals` are gone.
- Known loss: without the model, the 65 issues the old multipliers were tuned on go from hit@1 0.585 to 0.462
  (hit@10 0.923 to 0.985). The 55 later issues go from 0.382 to 0.418 (hit@10 0.800 to 0.909).

### Performance and installation
- Bound native source reads to at most eight workers while keeping SQLite
  writes ordered and transactional; recheck cloud-only, size and link status
  immediately before each read. Fall back to serial reads if workers cannot start.
- Rank and limit full-text candidates before fetching their bodies in the same
  SQLite read snapshot; retain ranking, source verification and truncation flags.
- Install Codex runtimes by verified content hash so active Windows MCP sessions
  do not block upgrades; reject a corrupt runtime before changing configuration.
- Record native 200–100,000-file scaling and wide-source query measurements,
  with source-equivalence, idle-resource and over-budget rollback assertions.
- Serialize `bm25_score` to three decimals in MCP and CLI JSON output. Ordering
  and hits are unchanged; the 17-digit tail cost about six model tokens per hit
  (mean raw tokens per query on the 115 frozen lookups: 263.8 to 243.0).

- Natural-language (concept) ranking demotes vendored copies (×0.5) and
  docs/examples/support scripts (×0.7) on the BM25 score, so project source
  outranks them on comparable matches. Issue localization (65 tasks): hit@1
  0.446 to 0.462, recall@10 0.808 to 0.823; five tasks improved, none worsened.
  A nested `packages` directory counts as vendored; a top-level one does not.
- Concept ranking also relaxes FTS5's fixed BM25 length normalisation (b 0.75
  to 0.3), so large central files are not penalised for their size. Together
  with the path weights: hit@1 0.446 to 0.538, recall@10 0.808 to 0.869 on 65
  issues (held-out half 0.464 to 0.536); 19 tasks improved, 5 worsened by one
  to three ranks.
- Concept ranking scores a file higher when query words name its definitions
  (symbol-name field, weight 1). hit@1 0.538 to 0.585 on 65 issues (held-out
  half 0.536 to 0.607); 11 tasks improved, 2 worsened by one rank. Measured on
  the same tasks, Graphify reaches 0.123 and codebase-memory 0.246 hit@1 from the
  raw issue title. Targets 0.60 overall / 0.90 recall@10 are not yet met.
- A task that names an identifier and adds at least two descriptive words (a problem report such as
  `MissingSchema error raised when schema present`) now also runs the concept search: identifier
  evidence stays first, `ranked` lists definition files first, and the concept matches fill the remaining
  budget. Bare lookups and "where ... defined" questions are unchanged. On the 65 development tasks this
  removes four cases where the gold file was missing from the output. Fresh 55-issue holdout: gold
  recall@10 0.706 to 0.761, hit@10 0.745 to 0.800, hit@3 0.691 to 0.727, hit@1 0.364 to 0.345; the
  60% / 90% targets remain unmet (FX-DEC-20261030-004).
- Concept-task text output opens with `ranked files, most likely first: ...`
  (five files, rank order); packing groups snippets by kind, so the rank was
  not visible. The JSON report carries the same list in a `ranked` field. In a live Claude Haiku study on eight
  held-out issues, Codaris-only sessions went from 4/8 to 6/8 correct and from
  420k to 143k tokens each (same issues the change was designed on; not an
  independent test).

### Added
- Optional lossless `format="compact"` for MCP lexical and exact-symbol results;
  the existing JSON object format remains the default.
- Exact-symbol `truncated` diagnostic for unexamined candidates, including
  stale candidates that exhaust the bounded verification window.
- `codaris_context` / `codaris context`: one call returns a name's definition,
  call sites with their enclosing function, or its tests, with a coverage line
  checked against `git grep`. Intent routing in English and Turkish.
- Owner-qualified call sites (`Type::method`, `self.method`, generics), with
  external-crate exclusion for Rust.
- Native Claude Code plugin (marketplace, skills, bundled MCP runtime).
- Codex plugin: the same MCP server and skills (`plugin/.codex-plugin`,
  `plugin/scripts/install-codex.ps1`).
- Persistent Tree-sitter definitions (Rust, Python, TypeScript/JavaScript, C++),
  SCIP and captured-LSP reference imports, bounded file impact.
- Watcher-backed MCP server (ReadDirectoryChangesW) with safe fallbacks.
- `codaris forget`: deletes this project's cached indexes; imported SCIP/LSP
  evidence must be imported again.
- Release ZIPs with a CycloneDX SBOM, SHA-256 files and build-provenance
  attestation.

### Fixed
- Windows MSVC packages link the CRT statically and are tested with only
  Windows system directories on PATH, exposing hidden compiler-DLL dependencies.
- Excerpt redaction now precedes truncation, preventing a quoted credential
  from escaping masking when its closing quote crosses the excerpt boundary.
- Evaluation guards freeze corpus/tool identities, count interrupted live
  attempts, require successful MCP evidence and correct nDCG duplicate ranks.
- Cloud-only OneDrive (Cloud Files) placeholders are no longer read, so
  indexing no longer downloads them. `codaris index` reports how many were left
  out.
- MCP tool errors no longer contain engine text or local paths.
- Removed, excluded or access-denied file text no longer survives in SQLite
  free pages, FTS5 segments or the WAL.
- A corrupt or newer-schema index fails closed instead of being rebuilt or
  misread.

### Security
- Offline-by-default validation; live model tests need explicit approval and
  verified Claude or Codex subscription login. API billing routes are blocked.
- No symlink or junction following; sensitive file names excluded from
  indexing, reads and imports.

### Known limitations
- Binaries are not Authenticode-signed; certificate signing is not configured.
- Call sites outside Rust are name-based, not type-resolved.
- Cloud-only files are not searchable until made available offline.
- Tested on Windows 11 and Windows Server CI images; not on Windows 10.
