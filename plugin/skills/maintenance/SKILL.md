---
name: maintenance
description: Diagnose or explicitly maintain the local Codaris index and SCIP/LSP imports. Use only when the user explicitly asks for Codaris setup, index health, rebuilding, or semantic evidence import.
disable-model-invocation: true
---

# Codaris: operator-controlled maintenance

Use this skill in Codex or Claude Code only when the user requests maintenance.

This is an **explicit-user-only** skill. Codaris MCP search tools are read-oriented, but indexing and importing modify the local derived cache.

- Check the native runtime: `codaris doctor`, `codaris --version`. If installed as a self-contained plugin, use the bundled `bin/codaris` (`bin/codaris.exe` on Windows) in the plugin's actual directory instead of guessing PATH.
- Before assuming an index is healthy, use `codaris index-check` on the current project. This verifies structural consistency; it does not prove every filesystem event was observed.
- `codaris index` reconciles the repository and may take time. `codaris refresh <known path>` is for already indexed files and does not admit new ones.
- `codaris graph-import-scip <index.scip>` and `codaris graph-import-lsp <capture.json>` import **explicit, trusted local files**. Do not fetch or generate these silently; confirm the intended file and user's request first.
- Never weaken ignore rules, enlarge limits blindly, delete user data, install binaries, switch authentication providers, or make network calls to solve a missing runtime.
- On failure, explain the problem and continue with the client's built-in tools where possible.
