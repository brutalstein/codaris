# Candidate verification gate

This branch is a candidate, not a verified release. Previous benchmark results remain historical. In particular the Windows 0.4.0 comparison has inconsistent version labels and is not cryptographically tied to the claimed executable. Do not retrospectively replace those labels with guesses.

## Gates

1. All existing CI jobs and the three new evidence jobs must succeed on the candidate. Run the existing Rust formatting check; formatting must not be waived.
2. The new offline smoke suite checks Rust/Go callers, context, explicit paths, and conservative missing-path behavior. It records every sample, failure, binary and harness hash, source commit and CI run. It is an authored regression suite, not an independent benchmark or proof of general superiority.
3. Re-run independent compiler-oracle suites on pinned, separate repositories with the exact freshly built candidate and baseline binaries. Preserve errors, missing results, and all strata; do not tune on the final evaluation set. The Linux system harness now captures binary, corpus and oracle hashes. Run provenance must link a binary to its actual build checkout; a hash alone cannot prove this.
4. Re-run the Windows comparison from clean builds, without changing historical files. Test same-size edits with restored timestamps. Measure any performance cost of the safer stat-cache policy.
5. Paid live Claude Code and Codex A/B sessions are **not run by this change**. Use identical model versions, task snapshots, budgets and agent settings with and without the plugin; isolate runs, counterbalance order, score actual task success with tests, and report provider-reported input/output/cache tokens, billed cost, wall time and all failures. Do not infer savings from snippet size. Require an explicit budget and authenticated clients before launching sessions.

## Reproduce offline

    cargo build --locked --release -p codaris
    python -m pip install psutil==7.0.0
    python validation/harness/evidence_gate.py --binary target/release/codaris --out /tmp/codaris-evidence.json

On Windows, use target/release/codaris.exe and a suitable temporary output path. CI checks out the exact PR head and uploads the results; the source commit and clean tracked checkout are verified by the harness.

## Windows freshness cost, diagnostic only

The candidate disables the metadata-only unchanged-file fast path on Windows because a same-size edit with a restored modification time can otherwise retain stale index rows. `same_size_edit_with_restored_mtime_is_reindexed` checks that the next reconciliation finds the new source and that a stale search cannot cite the old source.

The [raw paired result](../validation/results/20261229-windows-pr51/reconcile-paired.json) compares clean `v0.4.0` (`7ef9e9b`) with candidate `42c273a` on one Windows x64 host and the same synthetic 10,000-file corpus. Across 20 counterbalanced pairs, unchanged `codaris index` averaged **159.7 ms** for the baseline and **422.4 ms** for the candidate. The paired mean cost was **262.7 ms** (bootstrap 95% interval **259.8–265.7 ms**). Process startup is included. The material regression buys freshness correctness; whether to accept it for a release remains an explicit decision. The measurement does not establish a cross-platform cost or generalize to other repository shapes.

From two clean checkouts on Windows, reproduce this diagnostic with one command (the harness builds both binaries with `cargo build --locked --release -p codaris`):

    python validation/harness/bench_windows_reconcile.py --baseline-checkout <v0.4.0-checkout> --candidate-checkout <42c273a-checkout> --out reconcile-paired.json

The JSON records both source commits, clean states, binary and lockfile hashes, compiler, build commands, corpus and harness hashes, seed, all 20 paired timings, and the interval. It is an authored synthetic diagnostic, not an independent language or competitor benchmark.
