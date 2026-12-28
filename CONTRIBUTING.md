# Contributing to Codaris

Codaris is a cross-platform Rust workspace targeting **Windows**, **macOS**, and **Linux** (MSRV Rust **1.89**).

## Non-Negotiable Invariants

1. **Client isolation**: Keep official Claude Code and Codex executables and their authentication completely separate. Never intercept credentials, impersonate official clients, or upload source code.
2. **Evidence before claims**: Every change to retrieval ranking, localization, or architecture heuristics must include reproducible measurements on held-out sets, confidence intervals, and an explicit account of false negatives and regressions.
3. **Zero `unsafe` and fail-closed safety**: Maintain `#![forbid(unsafe_code)]`, `#![deny(clippy::unwrap_used)]`, `#![deny(clippy::expect_used)]`, and strict JSON-RPC stdout purity for MCP.
4. **Cross-platform compatibility**: Never introduce OS-specific assumptions without proper `#[cfg(...)]` gating inside `codaris-core::platform` (or `codaris-watch`) and cross-platform tests.

## Local Verification Gate

Before opening a pull request, run:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo build --locked --release -p codaris
python3 -m unittest discover -s validation/harness -p 'test_*.py'
```

Report resource usage, retrieval relevance, and correctness separately. Prefer focused, well-tested modules over broad unverified changes, and file an issue or ADR first for protocol or schema changes.
