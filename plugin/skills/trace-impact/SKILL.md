---
name: trace-impact
description: Trace likely code dependencies, usages, tests and possible change impact with Codaris. Use when asked what calls a function, which modules depend on a file, what a refactor could break, or how changes propagate across modules.
---

# Codaris: conservative relationship and impact tracing

Use this skill in Codex or Claude Code; Read/Grep below also means Codex's equivalent file/shell tools.

1. Locate the **actual declaration** and enclosing implementation with `codaris_context` or `codaris_find_symbol`. Inspect the source using Read before claiming semantic relationships.
2. In TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby, ask `codaris_trace` for `callers`, `callees`, `references`, `implementations` or `impact` of a name, `Class.method` or `path:line`, or for the call `path` between two of them. For how one thing leads to another over base classes, replaceable methods and handed-over functions too, ask `codaris_investigate` (in the languages after Python only calls between two given ends) with `from` and `to`, or with a question when the ends are unknown. Every row has a tier: `inferred` is bound to that definition by static analysis of the current source, `possible` may be reached through run-time dispatch, `unresolved` only shares the name. Never report the last two as calls, and never read a missing row as proof that nothing calls it: calls through untyped values and installed packages stay unknown.
3. For lexical uses in other languages, call `codaris_context` using an exact identifier; respect candidate-window/truncation warnings. Lexical sites are not resolved calls.
4. If a verified SCIP/LSP snapshot was already imported, use `codaris_impact` for affected files (without one it follows the bound relationships of TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby files) or `codaris_graph_symbol` with an exact opaque symbol ID. Report producer, path and hash-backed evidence where available; classify multi-hop dependencies as **possible** impacts.
5. Check dynamic dispatch, overloaded names, generic implementations, macros, generated code and conditional compilation manually with the compiler or tests where appropriate. Use Grep/Read when Codaris cannot prove a relationship.
6. Report: confirmed source facts, likely impacts, ambiguous or unknown edges, recommended tests, and index freshness/coverage limitations. Do not state that a source-level reference proves execution.
7. Never automatically run `graph-import-scip`, `graph-import-lsp`, rebuild the index, or approve edits solely to increase graph coverage. Those are explicit operator actions.

When Codaris is unavailable, continue with the client's built-in navigation and report that relationship confidence is limited.
