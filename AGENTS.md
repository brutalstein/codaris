# Agent instructions for Codaris

Codaris is a cross-platform native Rust application targeting Windows, macOS, and Linux. Keep the official Claude Code and Codex executables and their authentication entirely separate from Codaris; do not fork/impersonate clients or access credentials. Avoid false performance claims. Any change to retrieval ranking must come with reference tests, measurements, and consideration of false negatives.

Review module boundaries in `docs/architecture.md`, threat boundaries in `SECURITY.md`, and milestone criteria in `docs/roadmap.md` before modifying code. Keep MCP stdout strictly JSON-RPC and logging on stderr. Never read unrelated directories or follow symlinks outside the authorized project. Real test evidence is mandatory before marking any milestone complete.

Run before finishing any change: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets`, `cargo build --locked --release -p codaris`, and `python -m unittest discover -s validation/harness -p 'test_*.py'`.
