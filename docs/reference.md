# Codaris technical reference

Detailed behaviour, limits and compatibility notes, moved here from the README.
Measured claims and their verdicts: [EVIDENCE.md](EVIDENCE.md).

## Capabilities

- Native Rust CLI for **Windows (x64)**, **macOS (arm64 & x64)**, and **Linux (x64 & arm64)** (`codaris` / `codaris.exe`).
- `codaris claude [flags...]` launches the official native `claude` (`claude.exe` on Windows) in the existing terminal and working directory, forwarding arguments.
- Claude Code & Codex native plugin works directly with **official `claude` / `codex`** (no `codaris claude` required): on-demand navigation/project-map/impact/maintenance skills and **15 MCP tools** (`codaris_context` discoverable upfront, `codaris_search`, `codaris_find_symbol`, `codaris_symbols`, `codaris_trace`, `codaris_investigate`, `codaris_architecture`, `codaris_impact`, `codaris_graph_symbol`, `codaris_blast_radius`, `codaris_refresh_semantic`, `codaris_capabilities`, `codaris_overview`, `codaris_rank`, `codaris_benchmark`). Self-contained SHA-256-checksummed release archives for all three OSes and a cross-platform source marketplace are available.
- Task-oriented context (`codaris context <task>`, MCP `codaris_context`): for a named identifier, its definition, every call site with the enclosing function, or its tests; for a named file, its definitions; otherwise a text search over the task words. Intent words are recognised in English and Turkish. A report with a coverage line and no truncation lists every code occurrence of the name; this claim is checked against `git grep` by `validation/harness/coverage_check.py`.
- Definition-first retrieval: queries matching a defined identifier (`GitignoreBuilder`, `gitignore builder`, `gitignore_builder`) return the definition first; other queries use SQLite FTS5 with camelCase-aware terms, ranked by query-term coverage, same-line co-occurrence and BM25. Every returned hit is source-hash verified; excerpts mask common credential shapes.
- Persisted Tree-sitter definitions with language-aware extraction for **12 languages**: Rust, Python, TypeScript/TSX, JavaScript/JSX, C, C++, Go, Java, Kotlin, C#, PHP and Ruby.
- Native cross-platform filesystem watcher (`ReadDirectoryChangesW` on Windows, `FSEvents` on macOS, excluded-dir-aware `inotify` on Linux) and incremental refresh of indexed files, with conservative full-scan fallbacks.
- Explicit SCIP protobuf imports and mergeable, captured LSP symbol-reference evidence. Neither launches an LSP server.
- Reverse file-impact lookup using source-backed semantic references; indirect impacts are only *potential*.
- Indexing does not upload source; excludes common secret filenames but is **not a secret scanner**. Text of removed or excluded files is zeroed from the index database (SQLite `secure_delete`, and a merge of the full-text segments). Single words of text that was only edited out can stay in the full-text index until enough edits have gathered (32 files, or 5% of the project) or a file is removed.
- Cross-platform CI: Windows (x64 + Server 2022), macOS (arm64 + x64), Linux (x64 + arm64), MSRV 1.89, format, lint, tests, offline harnesses, RustSec/cargo-deny supply-chain audit, CycloneDX SBOMs, and GitHub build-provenance attestations.

### What is **not** implemented

Live LSP orchestration, complete cross-language/type/call graph, a general adaptive search planner, verified project memory, full source-code secret scanning (only excerpt redaction of common credential shapes exists) and token telemetry inside the CLI. Retrieval, performance, security, real Claude Code integration and a small matched Claude Code A/B study are measured by the [validation suite](../validation/README.md); see its report for what was and was not shown. Codaris is still experimental. CLI searches reconcile before each query; warm MCP lexical and symbol lookups use a native watcher with safe fallbacks.

### Language support by capability

All admitted UTF-8 files receive lexical indexing. Syntax extraction, source binding, and imported evidence are separate capabilities; no compiler or language server runs by default.

| Language | Syntax definitions | Imports in architecture | Native source binding | Native callers/callees | Native multi-hop | Native impact | Compiler/LSP evidence |
|---|---|---|---|---|---|---|---|
| TypeScript/TSX, JavaScript/JSX | Yes | Yes | Partial static scopes, imports, types | Yes, with uncertainty | Yes, bounded | Yes | Optional imported SCIP/LSP |
| Python | Yes | Yes | Partial static scopes, imports, types | Yes, with uncertainty | Yes, bounded | Yes | Optional imported SCIP/LSP |
| Rust | Yes | Yes | Partial static modules, impls, receiver types; macros and `cfg` incomplete | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| Go | Yes | Yes, by the names used of each package | Partial static packages, interfaces, receiver types | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| Java | Yes | Yes, by the types named | Partial static packages, types, generics, overloads | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| C# | Yes | Yes, by the types named | Partial static namespaces, types, extension methods, overloads; `#if` groups as written first where they do not parse together | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| C, C++ | Yes | Yes, by `#include` | Partial static includes, namespaces, types, templates by name, overloads; macros are not expanded | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| Kotlin | Yes | Yes, by the types and free functions named | Partial static packages, types, generics, extensions, overloads, unwritten types; together with Java | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| PHP | Yes | Yes, by the types named and `require` | Partial static namespaces, traits, types from declarations and PHPDoc | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| Ruby | Yes | Yes, by the constants named and `require` | Partial static modules and mixins, types from the values that flow through the project; code written as text is not followed | Yes, with uncertainty | Explicit endpoints, calls and possible dispatch only | Yes | Optional imported SCIP/LSP |
| Vue, Svelte, Astro | No general syntax adapter | Embedded script imports only | No | No | No | No | Optional imported SCIP/LSP |
| Swift, Dart, Lua, SQL, shell, PowerShell, HTML/CSS, other text | No general syntax adapter | No; folder parts only | No | No | No | No | Optional imported SCIP/LSP |

Imported evidence is only as trustworthy as the supplied snapshot and its source hashes. Native binding was compared with compilers on open repositories: [BENCHMARKS](BENCHMARKS.md) has the numbers and where it falls short. A missing edge never proves two definitions are independent.

## Commands

| Command | MCP Tool | Purpose |
| :--- | :--- | :--- |
| `codaris context "<task>"` | `codaris_context` | Task-routed definitions, call sites, tests, or bug-report suspects within a token budget (EN/TR intents) |
| `codaris locate <report \| ->` | *(included in `codaris_context`)* | Ranked suspect functions for a pasted bug report with reasons & relations |
| `codaris trace <rel> <sym>` | `codaris_trace` | Static `callers`, `callees`, `references`, `implementations`, `impact`, or `path` (TS/JS/Python/Rust/Go/Java/Kotlin/C#/C/C++/PHP/Ruby; `inferred`/`possible`/`unresolved`) |
| `codaris investigate ...` | `codaris_investigate` | Multi-hop chains (`--from`/`--to` or plain question) with hash-checked step lines |
| `codaris architecture [target]` | `codaris_architecture` | Project parts, packages, entry points, interfaces, import edges, and dependency cycles |
| `codaris look <owner/name>` | `repo` param on 9 tools | Shallow-clone, index, map, and query any GitHub repository locally (`--update`, `--remove`) |
| `codaris search / find-symbol / symbols` | `codaris_search`, `codaris_find_symbol`, `codaris_symbols` | Definition-first FTS5 search, exact cached definitions, and Tree-sitter inspection |
| `codaris graph-import-{scip,lsp}` / `impact` | `codaris_graph_symbol`, `codaris_impact`, `codaris_blast_radius` | Explicit compiler-backed SCIP protobuf & captured-LSP reference graphs (no live LSP spawned) |
| `codaris index / index-check / forget / doctor` | `codaris_overview`, `codaris_capabilities`, `codaris_refresh_semantic` | Index lifecycle, corruption diagnostics, and cross-platform health checks |

**Supported syntax languages (12):** Rust, Python, TypeScript/TSX, JavaScript/JSX, C, C++, Go, Java, Kotlin, C#, PHP and Ruby. All other UTF-8 text files are indexed lexically. [Capability-by-language matrix](reference.md#language-support-by-capability) distinguishes syntax, native relationships, imported evidence and unsupported analysis.

### Optional 17.6 MB local embedding table

Codaris works out of the box with zero model files. To enable the dense ranking signals of the [older retrieval charts](results-before-0.5.md), place `model.safetensors` and `tokenizer.json` from [minishlab/blink-code-16M-int8](https://huggingface.co/minishlab/blink-code-16M-int8) (MIT, revision `fab6ed20`) inside `codaris-model/` next to the `codaris` binary (or under `<prefix>/share/codaris/codaris-model` / Codaris's user state directory) and re-run `codaris index`. Both files are strictly verified against pinned file sizes and **BLAKE3 digests**; Codaris never downloads models automatically.

---

## Claude Code & Codex native plugin (no `codaris claude` required)

Codaris runs as a **standard Claude Code or Codex plugin** across Windows, macOS, and Linux. It exposes 15 local MCP tools for task context, lexical search, exact symbol lookup, per-file syntax, static relationships in TS/JS/Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby, multi-hop investigation, architecture recovery, and optional imported SCIP/LSP evidence, plus on-demand skills. Built-in Read/Grep/Glob remain available whenever Codaris evidence is missing or incomplete.

**Recommended evaluation:** obtain the SHA-256-verified `codaris-claude-plugin.zip` artifact from a successful Windows CI run, extract its `codaris-plugin` directory, then run the official `claude --plugin-dir "C:\\Tools\\codaris-plugin"` in any repository. This artifact includes `bin/codaris.exe`; it does **not** download or install binaries at runtime.

**Developer/marketplace installation:** `claude plugin marketplace add brutalstein/codaris`, then `claude plugin install codaris@codaris-marketplace`. The source marketplace provides plugin files **only**. Configure an existing verified `codaris.exe` on PATH or set `CODARIS_BIN` to its absolute path. The plugin never secretly rebuilds or installs native code.

Try `/codaris:navigate`, `/codaris:map-project`, `/codaris:trace-impact` or ask Claude naturally (English or Turkish). The maintenance skill requires an explicit user invocation. Technical boundaries and verified installation steps: [plugin/README.md](../plugin/README.md).

**Trust boundary:** Tools report hash-verified *admitted* source evidence, not an exhaustive model of all code or type-resolved call edges. No plugin can guarantee zero risk or guaranteed token savings on all project sizes; large repositories, ignored files and incomplete indexers need conservative fallback and separate evidence.

## Build

Prerequisites: Windows 10/11 x64, recent stable Rust and Cargo (MSVC target). A native installation of official Claude Code is needed for `codaris claude`; it must expose `claude.exe` on `PATH`.

```powershell
cargo test --workspace --all-targets
cargo build --release -p codaris
```

For plugin-assisted Claude Code, copy `plugin/` **beside** `codaris.exe` and put that executable folder on `PATH` (or invoke with its full path). The plugin MCP config invokes `codaris.exe mcp` as a child process. The launcher prepends its executable directory to the child's `PATH` to keep that command resolvable.

```powershell
cd C:\Projects\YourProject
codaris doctor
codaris index
codaris search validate token
codaris claude
codaris claude --resume
```

If Codaris's bundled plugin is not present, the official Claude Code still launches, but will not have a Codaris search tool. Do not infer MCP usage from installation alone: inspect Claude's tools and benchmark actual task outcomes.

### Index recovery

Run `codaris index-check` to check the current project's cache without rebuilding
it. A corrupt cache is preserved. To rebuild it, stop Codaris MCP sessions for
this project, back up the cache if needed, then run `codaris forget` followed by
`codaris index`. `forget` deletes only this project's cached indexes; source
files and other projects' indexes are preserved. Imported SCIP/LSP evidence
must be imported again after deletion.

### Important compatibility scope

- The launcher specifically invokes official **native** `claude.exe`; legacy npm-based `.cmd` entrypoints are not supported. It never silently impersonates or overwrites a Claude executable.
- Codaris does not change the user's Claude Code settings or take over authentication.
- Local indexing has a 100,000-file reconciliation safety limit and scans UTF-8 files at most 512 KiB each. These are provisional bootstrap defaults.
- Git-ignore rules, hidden directories and common vendor/build directory filters apply. Ignored files will not be retrieved.
- Codaris's MCP adapter serves both the `initialize` handshake (2025-11-25, 2025-06-18, 2025-03-26, 2024-11-05) and the stateless 2026-07-28 protocol (`server/discover`, per-request `_meta` version). Claude Code 2.1.281 was tested for real via `--mcp-config`, `--plugin-dir` and `codaris claude`; it negotiates 2025-11-25.
- Build with the rustup MSVC toolchain (`rust-toolchain.toml`). A standalone `gnullvm` Rust earlier on `PATH` produces a `codaris.exe` that needs `libunwind.dll` and fails to start as an MCP server without it.
- Windows MSVC builds link the CRT statically. The package check runs the
  bundled executable with only Windows system directories on PATH, so a local
  compiler's DLLs cannot hide a missing runtime dependency.
- `ANTHROPIC_API_KEY` may affect official Claude Code authentication; `codaris doctor` warns without logging its value.

## Repositories from GitHub

| Command | What it does |
| --- | --- |
| `codaris look <address or owner/name>` | Saves the newest commit, indexes it and prints its map. A saved copy is shown without the network |
| `codaris look <owner/name> "<question or report>"` | Answers from the saved copy, like `codaris context` |
| `codaris look <repository> --ref <branch, tag or commit>` | Saves that version. A commit needs its full 40-character id |
| `codaris look` | Lists saved repositories with version and size |
| `codaris look --update <owner/name>` | Fetches the newest commit and indexes the changes |
| `codaris look --remove <owner/name>` | Deletes the copy, its map and its index |

An address may end in `/tree/<branch>`. A saved repository keeps one version; one saved at a tag or commit is not updated. The first download
needs 3 GB free on the disk. Git must be installed; private repositories work if your Git
can already read them. Copies are in `%LOCALAPPDATA%\Codaris\repos`, one commit deep, without submodules or LFS files. Update and
remove refuse if the copy has changes, commits or stashes of yours. Over MCP, `codaris_context`, `codaris_rank`, `codaris_search`,
`codaris_find_symbol`, `codaris_symbols` and `codaris_overview` take `repo: "owner/name"` once something is saved. A repository with file names Windows
cannot hold (such as `aux.c`) cannot be checked out, and Git's message says so.

In the map, "uses" means a file imports or names something only one other file defines. Names with several
definitions are left out, so a missing link proves nothing.

## Modules

| Crate | Responsibility |
| --- | --- |
| `codaris-core` | Cross-platform OS abstractions (`platform.rs`), canonical project root, private local storage identity, secret redaction, scan policies |
| `codaris-index` | Atomic SQLite/FTS5 lexical index, persisted definitions, linear ranker, optional local embeddings, architecture recovery, and task context engine |
| `codaris-syntax` | Bounded Tree-sitter definition extraction and local Rust receiver hints |
| `codaris-watch` | Native cross-platform filesystem watcher (Windows/macOS/Linux) and incremental refresh |
| `codaris-semantics` | Demand-driven static binder for TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby: scopes, imports, project settings, light types |
| `codaris-relations` | Static trace/investigate graphs, SCIP protobuf and captured-LSP reference evidence, reverse file impact |
| `codaris-mcp` | Modular JSON-RPC stdio server (`transport`, `schema`, `tools`, `lib`) exposing 15 bounded tools |
| `codaris-cli` | Cross-platform `codaris` executable, CLI subcommands, `codaris look`, `codaris hook`, official Claude launcher |
| `plugin/` | Cross-platform Claude Code & Codex plugin manifests, skills, and OS-native launchers (`start-mcp.{ps1,sh}`, `install-codex.{ps1,sh}`) |
| `scripts/` | End-user installers (`install.sh`, `install.ps1`) and deterministic cross-platform release packager (`package-release.py`) |

## Claude Code hooks (opt-in prototype)

The plugin registers no hooks. To have Claude Code receive context without calling a tool, print the settings and
merge the `hooks` block into `%USERPROFILE%\.claude\settings.json` yourself:

```powershell
C:\Tools\Codaris\codaris.exe hook settings
```

| Event | What Claude receives |
|---|---|
| Session start, `/clear`, compaction | A code map of at most 4,000 bytes: each source file with what its top comment says, how many files import it and where its main definitions start. Most imported first; tests and tooling are only counted. With more than 150 source files, half of the map names the other folders and their files instead |
| Each prompt | Definitions and sites for code the prompt names (`` `name` ``, `snake_case`, `camelCase`, a plain word the prompt uses as a name, as in "who calls compose" or "the Session class", a file, a pasted report); nothing otherwise |

Both work only inside a Git repository other than the home directory and print nothing on any failure. The
import links come from import statements in Rust, TypeScript, JavaScript and Python; other languages get files and
definitions only. They show neither calls at run time nor data flow. Measurements: [EVIDENCE](EVIDENCE.md).

## Why measurements matter

A smaller snippet is **not** verified token savings. The validation suite measures total model input/output/cache tokens and task success in matched Claude Code runs with and without Codaris ([report](../validation/FINAL_VALIDATION_REPORT.md)). The CLI still shows token savings as unavailable: a small study on a handful of tasks does not justify a per-session savings figure. The validation runner never starts a Claude session by default; live model tests need an explicit flag and approval ([validation/README.md](../validation/README.md)). Current status of every claim, with verdicts and limits: [docs/EVIDENCE.md](EVIDENCE.md).

See [Architecture](architecture.md), [Roadmap](roadmap.md), [Security](../SECURITY.md), [Contributing](../CONTRIBUTING.md), and [ADR-0001](adr/0001-native-cli-and-local-index.md).

## License

MIT. Codaris is an independent project and is not affiliated with Anthropic or the Claude brand.

### Incremental refresh (foundation)

After an initial `codaris index`, `codaris refresh src\\app.rs` updates **already
indexed** relative file paths through one SQLite transaction without walking the
whole project. Deleted or newly binary files lose their indexed entries. Paths
that are not already indexed are reported as **unknown** and require
`codaris index` to discover them; this is intentional so arbitrary paths cannot
bypass Git exclusions or secret-file filters. An invalid or escaping path aborts
the entire batch. A known file that cannot be read for a reason other than
deletion (for example locked by an editor mid-save) keeps its entry; hits are
re-verified against the live file hash, so it is never returned unverified.
CLI searches perform a full reconciliation; the MCP server uses the native
watcher described below.

## Native watcher-backed MCP (development milestone)

The long-lived `codaris mcp` process now initializes a Windows directory watcher on
its first search. Common content edits update known paths through one transaction,
with duplicate paths collapsed. Creation, deletion, renames, ignore-rule changes,
watcher errors, overflow and a periodic 120-second deadline force a safe full
reconciliation. A bounded channel prevents unbounded event-memory growth.

If the native watcher cannot be started, Codaris falls back to per-search full
reconciliation. The CLI `codaris search` remains a correctness-first full scan.
All hits still validate current file hashes before returning evidence. Native
filesystem notifications can be missing on remote/sync-backed filesystems; Codaris
is *eventually consistent* for newly added/changed matching files between
reconciliations, not a 100% synchronous snapshot guarantee. Avoid relying on
this as the sole correctness check when editing critical code.

Windows CI validates event classification, invalidation, protocol negotiation,
lexical fallback and optimized packaging. Real-world perf and race testing on
large repositories is a separate milestone; no token savings are claimed.


### Syntax-aware definition inspection (experimental)

`codaris symbols crates\\codaris-watch\\src\\lib.rs` uses a bounded local
Tree-sitter parser to return named function, type, class and method definitions
with source line ranges. The adjacent Claude plugin also exposes
`codaris_symbols` (one project-relative path per call). Rust, Python,
TypeScript/TSX/JavaScript-family and C++ are supported initially.

This **does not** infer callers, implementations, types, or semantic
cross-file references. Unsupported languages report an explicit fallback,
and files with syntax errors report that limitation. The analysis is
on-demand; project-wide definitions are persisted by the index described
below. No extra model tokens or remote service are used by the parser itself.

## Persistent AST definition index (experimental)

Codaris now stores syntax definitions in `symbol_state` and `symbols` SQLite
tables, using the file's BLAKE3 digest and an explicit extractor revision as
cache keys. After a first `codaris index`, unchanged supported files avoid
re-parsing by Tree-sitter. Lexical documents and symbol records are updated
or deleted in **one SQLite transaction**, including watcher targeted refreshes.
Previously created lexical databases are populated on their next reconciliation.

`codaris find-symbol WatchedIndex` looks up exact names across files with
1-based source line ranges and verifies the live file digest before publishing
results. The adjacent MCP tool `codaris_find_symbol` does the same. Exact names
are compared with SQLite's ASCII `NOCASE`, not language-specific name resolution.
CLI exact-symbol lookups still perform a full reconciliation. MCP symbol
lookups reuse the **same native watcher session** as lexical retrieval: warm
queries without relevant events avoid a whole-repository traversal.
The persistent symbol records avoid unchanged-file AST parsing.
Files with syntax errors are marked as such; no call relationships are inferred.

MCP `codaris_search` and `codaris_find_symbol` accept optional `format="compact"`.
The default remains `json` (objects in `hits`). Compact JSON replaces each hit
object with an array whose fields are named by the outer `columns` array. All
source strings, line numbers and evidence flags are retained. Compact `sync: 0`
represents all eight counters (`examined`, `indexed`, `unchanged`, `removed`,
`skipped`, `cloud_only`, `symbols_parsed`, `symbols_reused`) being zero. Any
nonzero counter keeps the full sync object. Other diagnostics are unchanged.
These are counters for this lookup, not a claim of complete project coverage.
JSON escaping still applies. Empty hits have empty columns. Unsupported formats
are rejected before accessing the index. Compact output can be slightly larger
for a single hit; savings depend on the result set.

Exact-symbol reports include `truncated`. It is true when the returned limit or
the bounded verification window leaves candidates unexamined. A zero-hit result
with `truncated=true` is not proof that the symbol is absent: stale candidates
can fill the verification window. Verify with source search in that case.

### Indexed-only AST security policy

CLI `codaris symbols <path>` and MCP `codaris_symbols` now only inspect
files admitted by the same code scanner used by the lexical index.
Unindexed, ignored, secret-named, traversal and stale paths cannot bypass
the repository's ignore policy through direct syntax inspection. CLI
reconciles before inspection; MCP processes watcher events and reconciles
periodically. Syntax definitions do **not** guarantee semantic references.

## Windows dependency and build verification

The tracked `Cargo.lock` fixes the resolved Rust dependency graph. Windows
CI enforces `--locked` for dependency resolution, Clippy, tests and native
Release builds. A separate runner checks the declared minimum Rust 1.89.0
compatibility. Release CI provides `codaris-windows-x64.zip` alongside its
SHA-256 checksum file; the ZIP includes the build compiler versions and lock
file. This is **not** a cryptographically signed or bit-for-bit reproducible
binary guarantee; see `docs/adr/0005-build-provenance.md`.

## Functions a bug report points to

```text
codaris locate "Cart total is one cent too low when a discount is used ..."
codaris locate --limit 20 --json - < report.txt
```

Lists up to 100 functions, likeliest first (10 unless `--limit` says otherwise), each with its file, lines, class, what in the report points to it, how it uses other listed
functions, and what stayed open. Paste the whole report with title and stack trace; `-` reads it from standard input, up to 1 MiB. `codaris_context`
starts its answer to a pasted report with the first of the same list: at most 15% of the budget, and no function far behind the first.

These are places to look first, not proven causes. `score` orders them and is not a probability. Relations come from static analysis and exist for Python, JavaScript and
TypeScript, the languages the order was fitted on. Tests, ignored files and new functions a fix would add are not listed.
Accuracy: [validation/results/20261226-function-localization-2](../validation/results/20261226-function-localization-2/NOTE.md), and on public benchmarks, with an
older build, [validation/results/20261225-function-localization](../validation/results/20261225-function-localization/NOTE.md).

## Context source scope and uncertainty

Every context report carries `scope`, including in JSON: only admitted indexed
files are searched, returned source is BLAKE3-verified when read, and lexical /
local-syntax relationships are not compiler-resolved. Use `missing`, `truncated`,
`stale_results_discarded`, `sync` and per-identifier `coverage` with this scope;
an empty result is not proof that excluded or unindexed code has no match.

Defect wording can broaden a named-symbol task to natural-language retrieval.
Explicit definition requests retain their definition behavior. Context retrieval
has a 128-candidate / 32-lexical-file boundary before token-budget packing;
named-symbol scans have a separate 400-file boundary. Rust local
annotations can support a receiver match; unresolved receivers and import aliases
are possible calls. This does not implement compiler type checking or cfg-aware
name resolution. Optional imported SCIP/LSP evidence remains a separate facility.

## Relationships: who calls what

TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby. No compiler, language server or installed package is needed, and no project code runs.

```powershell
codaris trace callers Store.save
codaris trace callees src\store.ts:42
codaris trace references Store
codaris trace implementations Store.save
codaris trace impact save --depth 3
codaris trace path main save
```

A symbol is a name, `Owner.name` or `path:line`; in Rust also `Owner::name` and `module::name`. In Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby calls and functions handed
over as values are bound, mentions of types and constants are not. `--limit` (40 by default, at most 5,000) bounds the rows, `--depth` (at most 8) the steps, and
`--json` adds the hash of every cited file. The MCP tool is `codaris_trace`.

| Label | Meaning |
|---|---|
| `inferred` | bound to that definition by scopes, imports and types in the current source |
| `possible` | bound to a method that the asked one overrides, so it may be reached at run time; or one of several overloads that the written arguments do not settle |
| `unresolved` | only the name is the same; what it refers to was not found out |
| `compiler` | from an imported SCIP or LSP index whose file is unchanged since; only with `--compiled` |

A missing row is not proof that nothing calls a function. Values of unknown type, installed packages, pytest fixtures and names built at run time
stay unknown. Accuracy: [validation/results/20261225-semantic-relations](../validation/results/20261225-semantic-relations/NOTE.md).

## Architecture: what a project is made of

```powershell
codaris architecture
codaris architecture --budget 4000 packages/core
codaris architecture --direction used-by @shop/core
codaris architecture "which part decides about retries"
```

Without words: the whole project. With a folder, file, package or part: that part, what it is made of and what it uses and is used by. With a question: the parts, files and functions that fit
its words best, marked as guessed. `--budget` is 2,000 tokens, 200 to 16,000, and holds for the text and for `--json`. The MCP tool is `codaris_architecture`.

| Statement | Where it comes from |
|---|---|
| package, its entry points | declared in `Cargo.toml`, `package.json`, `pyproject.toml`, `setup.cfg` or `go.mod` |
| purpose, decision | quoted from a manifest, a document or an opening comment, with file and line; may be out of date |
| part | inferred: folders, cut where imports cross least; declared packages stay apart |
| `a` -> `b` | import statements in files of `a` that lead to files of `b`, with lines; imports that only serve the type checker are marked |
| circle | parts that reach each other over such imports, those for types and tests left out |
| not known | imports that lead to no indexed file, and code in languages whose imports are not read |

Imports are read in Rust, TypeScript, JavaScript (also in Vue, Svelte and Astro files) and Python. Other languages get parts from folders alone. No arrow is no proof of independence: calls over a
network, plug-ins found at run time and generated code are not seen. A project that keeps all its files in one folder is one part.
Accuracy: [validation/results/20261226-architecture](../validation/results/20261226-architecture/NOTE.md).

## Investigating: how is A connected to B

Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby support explicit endpoints for static call paths and possible dispatch. The answer remains marked incomplete; plain-word endpoint discovery and other step kinds are not supported for these languages. Manifest-backed caller context uses the source binder where a target can be identified; unbound matches remain uncertain.

```powershell
codaris investigate --from handle_request --to Store.save
codaris investigate --from Command --to BaseCommand --follow extends
codaris investigate --budget 2000 "How does saving a form end up sending an e-mail?"
```

With `--from` and `--to` the answer is a chain, each step with the line that shows it. Without them the ends are guessed from the words, several short chains are shown and the
answer is marked `INCOMPLETE`. `--follow` limits the kinds of step (`call`, `extends`, `dispatch`, `passes`), `--depth` the steps (5, at most 8), `--budget` the size (1,200 tokens, 100 to 8,000);
`--json` gives stable paths, lines, tiers, unresolved calls and file hashes; it holds what the text at that budget holds and is larger. `searched_every_known_step` says that the search was not cut
short. It never says that two definitions are unconnected: where no path was found, `missing_path_means` says so. The MCP tool is `codaris_investigate`.

| Step | Meaning |
|---|---|
| `->` | calls, or creates an object |
| `-extends->` | has as base class or interface |
| `-possibly->` | the call names a method that this one replaces |
| `-hands over->` | passes or stores the function; when it runs is not known |

A path is a relationship in the source, not a record of what ran, and says nothing about data. A missing path is not proof that there is none: 52 of 604 real chains were not found on
held-out code. To find code by name use `codaris context`. Accuracy: [validation/results/20261226-multi-hop-investigation](../validation/results/20261226-multi-hop-investigation/NOTE.md).

## Semantic reference imports and impact graph (experimental)

Codaris supports explicit **SCIP protobuf** reference imports and a normalized
**captured LSP references** JSON adapter. Neither runs a language server or
executes downloaded indexers; you generate the source evidence separately.

```powershell
codaris graph-import-scip .\index.scip
codaris graph-symbol --at src\lib.rs 8 10
codaris impact crates\codaris-index\src\lib.rs
codaris impact crates\codaris-index\src\lib.rs 2
```

For normalized LSP reference captures, pass a JSON file with a single capture or an array of captures. Batched captures index many separate symbols with one file reconciliation. A
`definition` location and `references` locations, each with project-relative
`path` and zero-based `line`, `character` fields. Then run
`codaris graph-import-lsp capture.json`. The MCP tool `codaris_impact` exposes
previously imported verified evidence to Claude Code. Direct references are
source-backed; indirect file impact is marked **potential**, never a proven
call graph. SCIP imports replace the full semantic snapshot. Captured LSP imports now merge separate symbol identities, replacing only the same definition anchor and invalidating prior edges that reference updated source content. A capture remains a single-symbol reference set; all imported evidence is bounded and hash-verified.
See `docs/adr/0006-scip-lsp-evidence-graph.md` for format, budgets and limits.

`graph-symbol --at <relative-file> <line> <column>` resolves an imported identity
at a one-based line and zero-based **UTF-8 byte column**. Its MCP equivalent is
`codaris_graph_symbol` with `{ "path": "src/lib.rs", "line": 8, "column": 10 }`.
The existing exact `symbol` argument remains supported; choose one input form.
No compiler, indexer, model or network request runs during a lookup.

SCIP start/end ranges and producer encodings are retained in relations schema 3.
UTF-8/16/32 positions are checked at character boundaries and mapped to the query's
UTF-8 coordinates. Final empty lines after a newline are valid compiler positions.
Strictly enclosing module ranges yield to narrower token ranges; equal or
crossing ranges with distinct identities remain ambiguous. Captured LSP data has
points, so it requires the exact anchor; no token length is invented.

Results state `resolved`, `ambiguous`, `not_found`, `no_snapshot`, `not_imported`,
`incomplete` or `stale`. Only a unique uncapped match includes its source-backed
symbol evidence. Identity selection examines at most 128 candidate ranges;
evidence lists have their own explicit truncation flag. Unspecified encodings on
non-ASCII positions are incomplete, rather than guessed. Existing schema-2
identities remain available after migration, but reimport is required to recover
their encoding and full ranges. Older executables refuse schema 3.

This resolves **imported snapshot observations**, not a newly compiled project.
Changed/ignored source is rejected, but hash matching is not proof that all
dependencies, compiler flags or bindings elsewhere remain unchanged. Reimport
after relevant changes. Import limits remain 16 MiB, 1,000 documents and 100,000
occurrences; this does not establish complete semantics for arbitrary repositories.
