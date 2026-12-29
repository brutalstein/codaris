# Milestone 1 Evidence: Windows Filesystem Freshness and Indexing Performance

- **Host**: `Windows-11-10.0.26300-SP0` | CPU: `AMD64 Family 25 Model 97 Stepping 2, AuthenticAMD` (32 logical CPUs)
- **Filesystem**: `NTFS`
- **Compiler**: `rustc 1.97.0 (2d8144b78 2026-07-07)` | `cargo 1.97.0 (c980f4866 2026-06-30)`
- **Random Seed**: `20261229`

## 1. Pinned Clean Checkouts and Binaries

| Binary | Source Commit | Clean | Binary SHA-256 (prefix) | Cargo.lock SHA-256 (prefix) |
|---|---|---|---|---|
| `v0.4.0` | `7ef9e9bb54489442e7b2029b2651a18a51e3c1e6` | `True` | `cccdf5709b44bb5a...` | `75b1419bc5df4597...` |
| `baseline` | `04aa12e4d7680d290db9f790e9b1495ca5349994` | `True` | `f49dd46e9ad55dfb...` | `0a861cfcb8be72db...` |
| `candidate` | `83de4f802ec0851745c1f169f4e12855d1a90b06` | `True` | `c74e392a6b631dc5...` | `d2357a36e228eff4...` |

## 2. Freshness Regression Proof (Vulnerable v0.4.0 vs Candidate)

- **Original `v0.4.0`** restored-mtime same-size edit past 2s guard: `passed=False` (`resync_stdout`: `Indexed 0 changed, 1 unchanged, 0 removed, 0 skipped (examined 1)`, `found_new=False`) — **FAILS as expected (stale index retained)**.
- **Candidate** restored-mtime same-size edit past 2s guard: `passed=True` (`warm_files_read=0`, `resync_stdout`: `Indexed 1 changed, 0 unchanged, 0 removed, 0 skipped (examined 1)`, `found_new=True`) — **PASSES while verifying unchanged sync reads 0 files / hashes 0 bytes**.
- **All portable freshness checks**: `PASS` (8/8 passed).

## 3. Primary 10,000-File Unchanged Reconciliation (n=30 counterbalanced pairs)

| Binary | Mean (ms) | p50 (ms) | p95 (ms) | p99 (ms)* | Max (ms) | Mean CPU (ms) | Peak RSS (MiB) | Index Size (MiB) | Files Read | Bytes Hashed |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `v0.4.0` | 158.4 | 157.6 | 165.8 | 174.2 | 177.3 | 117.7 | 27.3 | 28.42 | - | - |
| `baseline` | 434.4 | 432.3 | 451.9 | 461.4 | 464.9 | 1855.7 | 28.7 | 28.42 | - | - |
| `candidate` | 275.9 | 276.1 | 291.2 | 294.0 | 294.9 | 836.5 | 21.1 | 28.75 | 0 | 0 |

- **Candidate vs Conservative Baseline**: mean diff **`-158.5 ms`** (**`-36.49%`**), bootstrap 95% CI: **`[-162.8, -154.3] ms`** (`[-37.30%, -35.67%]`).
- **Candidate vs Vulnerable `v0.4.0`**: mean diff **`+117.5 ms`** (bootstrap 95% CI: `[+113.7, +121.2] ms`).
- *Tail percentile caveat*: With `n=30`, `p99` is effectively determined by the top 1–2 observations; with `n=6..10` (50k/100k scaling), `p95`/`p99` have low tail reliability and approach `max`.

## 4. Scaling and Real Repository Unchanged Reconciliation

| Corpus | Files | Reps | v0.4.0 Mean (ms) | Baseline Mean (ms) | Candidate Mean (ms) | Candidate vs Baseline | 95% Bootstrap CI (ms) | Candidate Files Read |
|---|---:|---:|---:|---:|---:|---:|---|---:|
| `synthetic-1k` | 1000 | 30 | 130.5 | 161.7 | 151.2 | -10.5 ms (-6.5%) | [-12.7, -8.4] | 0 |
| `synthetic-10k` | 10000 | 30 | 158.4 | 434.4 | 275.9 | -158.5 ms (-36.5%) | [-162.8, -154.3] | 0 |
| `synthetic-50k` | 50000 | 10 | 309.5 | 1642.6 | 848.3 | -794.3 ms (-48.4%) | [-817.8, -770.4] | 0 |
| `synthetic-100k` | 100000 | 6 | 523.6 | 3425.3 | 1640.9 | -1784.4 ms (-52.1%) | [-1824.7, -1731.9] | 0 |
| `ripgrep` | 213 | 30 | 123.5 | 135.3 | 133.8 | -1.5 ms (-1.1%) | [-3.7, +0.5] | 0 |
| `tokio` | 782 | 30 | 126.5 | 154.8 | 145.2 | -9.6 ms (-6.2%) | [-12.3, -6.9] | 0 |
| `vscode` | 7661 | 15 | 225.4 | 422.6 | 349.2 | -73.4 ms (-17.4%) | [-85.5, -61.7] | 0 |

## 5. Cold Indexing, Incremental Updates, Cold CLI Search, and Warm MCP Queries

### Cold Indexing (wall ms / peak RSS MiB)

| Corpus | v0.4.0 | Baseline | Candidate | Candidate Files Read / Bytes Hashed |
|---|---:|---:|---:|---:|
| `synthetic-1k` | 247.8 ms (18 MiB) | 460.0 ms (19 MiB) | 239.3 ms (19 MiB) | 1000 / 479599 |
| `synthetic-10k` | 1182.5 ms (57 MiB) | 1159.8 ms (57 MiB) | 1119.4 ms (58 MiB) | 10000 / 4812395 |
| `synthetic-50k` | 5754.9 ms (110 MiB) | 5665.4 ms (108 MiB) | 5380.7 ms (91 MiB) | 50000 / 24113176 |
| `synthetic-100k` | 12014.9 ms (162 MiB) | 11594.5 ms (160 MiB) | 11184.6 ms (129 MiB) | 100000 / 48240398 |
| `ripgrep` | 341.6 ms (36 MiB) | 349.2 ms (35 MiB) | 363.5 ms (40 MiB) | 201 / 2994992 |
| `tokio` | 555.2 ms (43 MiB) | 557.8 ms (43 MiB) | 527.2 ms (48 MiB) | 763 / 5311489 |
| `vscode` | 6653.8 ms (163 MiB) | 7038.7 ms (165 MiB) | 6549.0 ms (173 MiB) | 6878 / 76680752 |

### Incremental Updates & Queries on `synthetic-10k` and `tokio`

| Workload | Reps | v0.4.0 Mean (ms) | Baseline Mean (ms) | Candidate Mean (ms) | Candidate vs Baseline |
|---|---:|---:|---:|---:|---:|
| 10k Single-file update | 10 | 180.9 | 445.6 | 289.6 | -156.0 ms (-35.0%) |
| 10k Batch-50 update | 10 | 217.5 | 500.9 | 337.9 | -163.0 ms (-32.5%) |
| 10k Delete/Create/Replace (30) | 10 | 183.9 | 461.0 | 301.7 | -159.3 ms (-34.5%) |
| 10k Cold CLI search | 30 | 163.9 | 436.5 | 273.4 | -163.1 ms (-37.4%) |
| tokio Cold CLI search | 30 | 133.2 | 159.8 | 151.9 | -7.9 ms (-5.0%) |

### Warm MCP Queries (`tokio`, watched session, n=15 per tool)

| Binary | `codaris_search` Mean/p50 (ms) | `codaris_find_symbol` Mean/p50 (ms) | `codaris_context` Mean/p50 (ms) | RSS (MiB) | `sync.examined == 0` |
|---|---:|---:|---:|---:|---|
| `v0.4.0` | 2.82 / 2.76 | 1.06 / 1.02 | 7.99 / 7.86 | 15.2 | `True` |
| `baseline` | 2.73 / 2.71 | 1.04 / 1.04 | 7.99 / 7.85 | 16.4 | `True` |
| `candidate` | 2.75 / 2.70 | 1.03 / 1.01 | 8.01 / 7.85 | 15.3 | `True` |

## 6. Charts

![chart_primary_10k_reconcile.png](chart_primary_10k_reconcile.png)

![chart_scaling_synthetic.png](chart_scaling_synthetic.png)

![chart_real_repos_and_incremental.png](chart_real_repos_and_incremental.png)

## 7. Rejected / Failed Experiments and Known Limitations

- **Rejected `FileIdBothDirectoryInfo` directory-enumeration fast path**: Measured ~11.8 ms on 10,000 files (vs ~107 ms for handle-based queries), but empirical testing on Windows 11 NTFS proved that while a writer holds an open file handle and flushes writes before closing, NTFS does not immediately propagate updated `$STANDARD_INFORMATION` (`ChangeTime`, `LastWriteTime`, `EndOfFile`) into the parent directory's `$FILE_NAME` index entry. Rejected in favor of handle-based `GetFileInformationByHandleEx(FileBasicInfo)` + `GetFileInformationByHandle` (`BY_HANDLE_FILE_INFORMATION`) on NTFS (`FileStandardInfo` + `FileIdInfo` on ReFS), which reads live MFT `$STANDARD_INFORMATION` directly.
- **Rejected `BY_HANDLE_FILE_INFORMATION`-only (`winapi-util`) without `ChangeTime`**: `BY_HANDLE_FILE_INFORMATION` omits NTFS `ChangeTime`, so a same-size in-place edit with restored `LastWriteTime` leaves every field unchanged and fails the freshness regression.
- **Windows `ChangeTime` threat boundary**: Unlike POSIX `ctime`, a local caller with `FILE_WRITE_ATTRIBUTES` can theoretically explicitly forge `ChangeTime` via `SetFileInformationByHandle(FileBasicInfo)` (standard tools such as `SetFileTime`, `os.utime`, `File::set_modified`, `git`, `robocopy`, `tar`, and `icacls` always advance `ChangeTime`). Every returned citation in `search`, `find_symbol`, `context`, `trace`, `investigate`, `impact`, and `architecture` still re-verifies the live file BLAKE3 digest, so stale text is never cited even under forged `ChangeTime`.
- **Conservative fallback scope**: UNC/SMB shares, FAT32/exFAT, removable/remote drives, hard-linked files (`NumberOfLinks > 1`), files within the 2-second racy window on either `mtime` or `ChangeTime`, future timestamps, and rows missing `file_identity` fall back conservatively to full content read and BLAKE3 hashing.
- **Host scope**: Measurements come from a single local Windows 11 NTFS host with process startup included; they do not establish cross-platform Linux/macOS performance.

## 8. Exact Reproduction Commands

```powershell
python validation/harness/bench_milestone1.py --v040-commit 7ef9e9bb54489442e7b2029b2651a18a51e3c1e6 --baseline-commit 04aa12e4d7680d290db9f790e9b1495ca5349994 --candidate-commit 83de4f802ec0851745c1f169f4e12855d1a90b06 --out validation/results/20261229-milestone1-windows-freshness
python validation/harness/verify_freshness.py --binary target/release/codaris.exe
```
