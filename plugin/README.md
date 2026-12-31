# Codaris for Claude Code and Codex (Windows, macOS, Linux)

A local-first, on-demand code-navigation plugin for **the official Claude Code CLI** (including Claude Code in VS Code) and **OpenAI Codex**. Codaris MCP is the native Rust engine; the skills route code questions and explain uncertainty. The plugin does not replace Claude or Codex, touch authentication, run network services, launch paid model tests, or override built-in search.

## Installation paths

### 1. Install the Codaris CLI + Marketplace plugin (recommended)

Install a verified Codaris release first:

**macOS / Linux**
```sh
curl -fsSL https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.sh | sh
```

**Windows (PowerShell)**
```powershell
irm https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.ps1 | iex
```

Then register the Claude Code marketplace plugin:
```sh
claude plugin marketplace add brutalstein/codaris
claude plugin install codaris@codaris-marketplace
```

**Important:** the marketplace installs the plugin *source*, **not** the compiled binary. Ensure `codaris` (`codaris.exe` on Windows) is on `PATH`, or set the explicit absolute `CODARIS_BIN` environment variable when using a self-contained plugin bundle. Codaris never downloads an executable at runtime.

### 2. Self-contained per-OS plugin archive (zero PATH dependency)

Download `codaris-claude-plugin-<os>-<arch>.zip` (Windows) or `.tar.gz` (macOS/Linux) from the GitHub Releases page, verify its `.sha256` checksum and GitHub build-provenance attestation, extract it to a trusted folder, and launch Claude Code:

```sh
claude --plugin-dir "/path/to/codaris-plugin"
```

The archive bundles its native `bin/codaris` (`bin/codaris.exe` on Windows) and an OS-native fail-closed launcher (`scripts/start-mcp.sh` on macOS/Linux, `scripts/start-mcp.ps1` on Windows) that refuses any implicitly shadowed binary inside the working repository.

### 3. Install in Codex

**macOS / Linux**
```sh
./plugin/scripts/install-codex.sh --binary /path/to/codaris
```

**Windows (PowerShell)**
```powershell
.\plugin\scripts\install-codex.ps1 -Binary C:\Tools\Codaris\codaris.exe
```

The installer registers a local marketplace with the official Codex client, copies the verified binary into an immutable SHA-256-addressed runtime directory (`~/Library/Application Support/Codaris/codex-runtimes/<sha256>` on macOS, `~/.local/share/Codaris/codex-runtimes/<sha256>` on Linux, `%LOCALAPPDATA%\Codaris\codex-runtimes\<sha256>` on Windows), and binds its exact path in `.mcp.codex.json`. Reinstalling preserves active MCP sessions.

## Native tools (15 MCP tools)

All tools are exposed over standard JSON-RPC stdio:
- `codaris_context` — small task-focused source excerpts, marked `anthropic/alwaysLoad`.
- `codaris_search` — lexical FTS5 code/file discovery with definition-first ranking.
- `codaris_find_symbol` — exact cached Tree-sitter definitions.
- `codaris_symbols` — syntax definitions for one indexed file (12 languages).
- `codaris_trace` — callers, callees, references, implementations, impact, and call paths in TypeScript, JavaScript, and Python, bound by static analysis and labelled `inferred`, `possible`, or `unresolved`.
- `codaris_architecture` — inferred project components, packages, interfaces, entry points, and verified import edges.
- `codaris_investigate` — multi-hop chains between definitions (or plain-language questions) with hash-checked step evidence.
- `codaris_impact` — potential file impact from imported SCIP/LSP snapshots or the call graphs of the twelve supported languages.
- `codaris_graph_symbol` — source-verified typed observations by exact opaque SCIP/LSP symbol identity or UTF-8 source position.
- `codaris_capabilities` — zero-scan engine capability and safety-limit contract.
- `codaris_overview` — bounded project inventory and hash-verified landmark candidates.
- `codaris_rank` — linear-weighted file ranking (plus optional local embedding model), with scores and reasons.
- `codaris_blast_radius` — transitive affected files from imported SCIP/LSP snapshots.
- `codaris_refresh_semantic` — detects files whose imported SCIP/LSP evidence is stale.
- `codaris_benchmark` — ranked-query summary for comparative measurement.

Skills (lightweight descriptions; bodies load on demand):
- `/codaris:navigate`: task-focused code location and verified edits.
- `/codaris:map-project`: initial project architecture reconnaissance.
- `/codaris:trace-impact`: conservative dependencies and change consequences.
- `/codaris:maintenance`: **manually invoked only**, for index health and optional graph imports.

## Boundaries and troubleshooting

- The plugin never registers destructive hooks, overrides client permissions, replaces Grep/Glob/Read, downloads executables at runtime, or starts paid model sessions.
- Corrupt SQLite caches fail closed and are preserved for inspection (`codaris index-check`, `codaris forget`, `codaris index`).
- Safety caps: **100,000 files / 512 KiB per admitted file**, no symlink following outside the workspace, and user-private (`0700` on Unix / user ACL on Windows) index storage.
- If Codaris is missing or unavailable, the client's built-in Read/Grep/Glob tools continue normally.

## Validation

```sh
python validation/harness/plugin_check.py --plugin plugin --marketplace .claude-plugin/marketplace.json --binary target/release/codaris --out plugin-validation.json
```

The offline validator exercises the native MCP server from a directory containing spaces, verifies all 15 tools and `codaris_context` upfront loading, checks `CODARIS_BIN` override behavior, and confirms missing runtimes fail closed with exit code 127 and zero model/API calls.
