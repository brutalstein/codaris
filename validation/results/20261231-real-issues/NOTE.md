# 1,148 real issues, opened once

2026-12-31, Linux, 4 cores. Codaris at commit 8633494, whose order of files and lines was frozen before these sets were opened; Semble 0.9.2 with its default model.
Sets: SWE-bench Multilingual (299), SWE-bench Lite (300), Loc-Bench V1 (549 of 551; the commits of two are gone). 210 projects. How it is asked and scored:
[`issue_benchmark.py`](../../harness/issue_benchmark.py). No issue was read, only scores.

- [`codaris-semble.json`](codaris-semble.json): both tools on all sets, by set and by language, with token budgets. Differences with 95% intervals over whole projects.
- [`multilingual-baselines.json`](multilingual-baselines.json): the same for BM25 and ripgrep on SWE-bench Multilingual.
- [`before.json`](before.json): Codaris at 8e570c4, before the round of trials that led here, on the same issues.

| | Codaris | Semble | Difference |
|---|---:|---:|---:|
| hit@1 | 64.0 | 37.7 | +26.3 [+22.8, +30.1] |
| hit@5 | 84.3 | 64.5 | +19.8 [+16.1, +24.1] |
| hit@10 | 89.3 | 74.0 | +15.3 [+12.6, +19.0] |
| MRR@10 | 71.7 | 49.5 | +22.2 [+19.3, +25.9] |
| issues with a changed line shown in 1,000 tokens | 43.0 | 17.6 | +25.4 [+22.1, +28.9] |

What did not go well:

- Rust came out lower than before the round (hit@1 58.7 → 52.2, hit@10 91.3 → 84.8, 46 issues, intervals reach zero). Nothing was changed for it: the sets stay unread.
- JavaScript, TypeScript and Go start right in fewer than half of the issues.
- `asked_ms` is a whole process per question for Codaris and a call inside a running process for Semble, on a busy machine. For times see
  [20261231-rivals](../20261231-rivals/NOTE.md).
- `named@…` of Codaris is 0.2 to 0.3 too high in the files here: a name without its folder counted as naming the file. It no longer does; with the full path alone the four
  budgets give 84.0, 87.2, 87.4 and 87.4, as in [BENCHMARKS.md](../../../docs/BENCHMARKS.md). Semble and every other measure stay the same.

After this run the answer's text changed (a shorter header, more further files by name in small budgets: trial 31), and questions got faster with the same answers. The scores
above are those of the frozen version.
