# Findex for Claude Code and Codex (Windows, macOS, Linux)

A local-first, on-demand code-navigation plugin for **the official Claude Code CLI** (including Claude Code in VS Code) and **OpenAI Codex**. Findex MCP is the native Rust engine; the skills route code questions and explain uncertainty. The plugin does not replace Claude or Codex, touch authentication, run network services, launch paid model tests, or override built-in search.

## Installation paths

### 1. Install the Findex CLI + Marketplace plugin (recommended)

Install a verified Findex release first:

**macOS / Linux**
```sh
curl -fsSL https://raw.githubusercontent.com/brutalstein/findex/main/scripts/install.sh | sh
```

**Windows (PowerShell)**
```powershell
irm https://raw.githubusercontent.com/brutalstein/findex/main/scripts/install.ps1 | iex
```

Then register the Claude Code marketplace plugin:
```sh
claude plugin marketplace add brutalstein/findex
claude plugin install findex@findex-marketplace
```

**Important:** the marketplace installs the plugin *source*, **not** the compiled binary. Ensure `findex` (`findex.exe` on Windows) is on `PATH`, or set the explicit absolute `FINDEX_BIN` environment variable when using a self-contained plugin bundle. Findex never downloads an executable at runtime.

### 2. Self-contained per-OS plugin archive (zero PATH dependency)

Download `findex-claude-plugin-<os>-<arch>.zip` (Windows) or `.tar.gz` (macOS/Linux) from the GitHub Releases page, verify its `.sha256` checksum and GitHub build-provenance attestation, extract it to a trusted folder, and launch Claude Code:

```sh
claude --plugin-dir "/path/to/findex-plugin"
```

The archive bundles its native `bin/findex` (`bin/findex.exe` on Windows) and an OS-native fail-closed launcher (`scripts/start-mcp.sh` on macOS/Linux, `scripts/start-mcp.ps1` on Windows) that refuses any implicitly shadowed binary inside the working repository.

### 3. Install in Codex

**macOS / Linux**
```sh
./plugin/scripts/install-codex.sh --binary /path/to/findex
```

**Windows (PowerShell)**
```powershell
.\plugin\scripts\install-codex.ps1 -Binary C:\Tools\Findex\findex.exe
```

The installer registers a local marketplace with the official Codex client, copies the verified binary into an immutable SHA-256-addressed runtime directory (`~/Library/Application Support/Findex/codex-runtimes/<sha256>` on macOS, `~/.local/share/Findex/codex-runtimes/<sha256>` on Linux, `%LOCALAPPDATA%\Findex\codex-runtimes\<sha256>` on Windows), and binds its exact path in `.mcp.codex.json`. Reinstalling preserves active MCP sessions.

## Native tools (15 MCP tools)

All tools are exposed over standard JSON-RPC stdio:
- `findex_context` — small task-focused source excerpts, marked `anthropic/alwaysLoad`.
- `findex_search` — lexical FTS5 code/file discovery with definition-first ranking.
- `findex_find_symbol` — exact cached Tree-sitter definitions.
- `findex_symbols` — syntax definitions for one indexed file (9 languages).
- `findex_trace` — callers, callees, references, implementations, impact, and call paths in TypeScript, JavaScript, and Python, bound by static analysis and labelled `inferred`, `possible`, or `unresolved`.
- `findex_architecture` — inferred project components, packages, interfaces, entry points, and verified import edges.
- `findex_investigate` — multi-hop chains between definitions (or plain-language questions) with hash-checked step evidence.
- `findex_impact` — potential file impact from imported SCIP/LSP snapshots or static TS/JS/Python bindings.
- `findex_graph_symbol` — source-verified typed observations by exact opaque SCIP/LSP symbol identity or UTF-8 source position.
- `findex_capabilities` — zero-scan engine capability and safety-limit contract.
- `findex_overview` — bounded project inventory and hash-verified landmark candidates.
- `findex_rank` — linear-weighted file ranking (plus optional local embedding model), with scores and reasons.
- `findex_blast_radius` — transitive affected files from imported SCIP/LSP snapshots.
- `findex_refresh_semantic` — detects files whose imported SCIP/LSP evidence is stale.
- `findex_benchmark` — ranked-query summary for comparative measurement.

Skills (lightweight descriptions; bodies load on demand):
- `/findex:navigate`: task-focused code location and verified edits.
- `/findex:map-project`: initial project architecture reconnaissance.
- `/findex:trace-impact`: conservative dependencies and change consequences.
- `/findex:maintenance`: **manually invoked only**, for index health and optional graph imports.

## Boundaries and troubleshooting

- The plugin never registers destructive hooks, overrides client permissions, replaces Grep/Glob/Read, downloads executables at runtime, or starts paid model sessions.
- Corrupt SQLite caches fail closed and are preserved for inspection (`findex index-check`, `findex forget`, `findex index`).
- Safety caps: **100,000 files / 512 KiB per admitted file**, no symlink following outside the workspace, and user-private (`0700` on Unix / user ACL on Windows) index storage.
- If Findex is missing or unavailable, the client's built-in Read/Grep/Glob tools continue normally.

## Validation

```sh
python validation/harness/plugin_check.py --plugin plugin --marketplace .claude-plugin/marketplace.json --binary target/release/findex --out plugin-validation.json
```

The offline validator exercises the native MCP server from a directory containing spaces, verifies all 15 tools and `findex_context` upfront loading, checks `FINDEX_BIN` override behavior, and confirms missing runtimes fail closed with exit code 127 and zero model/API calls.
