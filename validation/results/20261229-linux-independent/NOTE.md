# Independent Linux benchmarks of v0.4.0 (2026-12-29)

Five harnesses (`validation/harness/bench_linux_*.py`) by authors who did not work on the engine, on one shared 4-core Linux x64 container.
Development repositories: requests, ripgrep, hono, zod, xstate, fastapi, bat, mux, urfave/cli. Kept apart: click, httpx, zustand, pinia, clap, fd, cobra, gin.

| Part | State | Codaris leads | Codaris trails |
|---|---|---|---|
| `systems_callgraph` (Rust, Go; truth: rust-analyzer, gopls) | complete | none for v0.4.0; with `rust-go-trace` callers, callees and paths tie the best tool | v0.4.0 scores 0; with the change Rust callers −.021 against repowise, interval reaching zero |
| `typed_callgraph` (TS, Python; truth: tsc, pyright) | accuracy complete, latency partial (requests, fastapi, hono, zod) | caller F1 .99 against .96, callee F1 .98 against .96 on repositories kept apart | p95 11.4 ms and p99 52 ms against 1.8 and 3.8 ms of codegraph: the first question about a target |
| `retrieval` (files a commit changed) | complete, latency not measured | MRR@10 .709 against .591 on repositories kept apart; +.046 over BM25 without tests and documents | click, fd, zustand |
| `context_budget` | budgets complete; staleness only a pilot on requests | file recall and precision at 1,000 to 4,000 tokens | hunk recall at 500 tokens −.085 against codebase-memory-mcp; ties elsewhere |
| `speed` | partial: requests, ripgrep, hono | index time, disk, cold and edit time against the index-based tools | `rg` and `git grep` for a cold search (1.5 and 2.5 times) |

Not measured: Semble, whose models could not be downloaded there, and every cell named partial above. No claim is made from those cells.
Intervals over two or three repositories are weak evidence.
