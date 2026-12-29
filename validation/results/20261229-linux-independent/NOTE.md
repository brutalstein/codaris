# Independent Linux benchmarks of v0.4.0 (2026-12-29)

Four harnesses (`validation/harness/bench_linux_*.py`) by authors who did not work on the engine, on one shared 4-core Linux x64 container.
Development repositories: requests, ripgrep, hono, zod, xstate, fastapi, bat, mux, urfave/cli. Kept apart: click, httpx, zustand, pinia, clap, fd, cobra, gin.

| Part | State | Codaris leads | Codaris trails |
|---|---|---|---|
| `systems_callgraph` (Rust, Go; truth: rust-analyzer, gopls) | complete | none for v0.4.0; with `rust-go-trace` callers and paths tie the best tool | v0.4.0 scores 0; with the change callees −.025 against codegraph, Rust callers −.023 against repowise |
| `typed_callgraph` (TS, Python; truth: tsc, pyright) | accuracy complete, latency partial (requests, fastapi, hono, zod) | caller F1 .99 against .96, callee F1 .98 against .96 on repositories kept apart | p95 11.4 ms and p99 52 ms against 1.8 and 3.8 ms of codegraph: the first question about a target |
| `context_budget` | budgets complete; staleness only a pilot on requests | file recall and precision at 1,000 to 4,000 tokens | hunk recall at 500 tokens −.085 against codebase-memory-mcp; ties elsewhere |
| `speed` | partial: requests, ripgrep, hono | index time, disk, cold and edit time against the index-based tools | `rg` and `git grep` for a cold search (1.5 and 2.5 times) |

Not measured: Semble, whose models could not be downloaded there, and every cell named partial above. No claim is made from those cells.
Intervals over two or three repositories are weak evidence.


## Subsequent branch results (historical, not a consolidated-engine result)

See [NOTE-rust-macro-followup.md](NOTE-rust-macro-followup.md), [systems_callgraph-rust-go-macros.json](systems_callgraph-rust-go-macros.json) and [retrieval-v0.4.0.json](retrieval-v0.4.0.json), preserved from `074a3dcd85843dd0c70341d8c25b27b5be209d8a`. The original trace result above is unchanged. The exact build provenance of those historical binaries is incomplete. Do not attribute either benchmark to the new consolidated candidate.
