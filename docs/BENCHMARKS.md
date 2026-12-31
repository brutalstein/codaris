# Benchmarks

What Codaris 0.5.0 was measured on, against whom, and where it is ahead, level or behind. The question, the measures and the rule for a claim were
[written down before](engineering/MEASURING_BAR_20261230.md) the numbers. *Ahead* means that the 95% interval of the difference lies above zero.

Everything ran on one Linux machine (4 cores, 15 GB) on 2026-12-31. Raw results: [real issues](../validation/results/20261231-real-issues/NOTE.md),
[calls and speed](../validation/results/20261231-rivals/NOTE.md). Results of earlier versions are [kept as they were](benchmarks-before-0.5.md).

| Question | Codaris is |
|---|---|
| Which file does a bug report want changed? | **ahead** of Semble, BM25 and ripgrep |
| How much of the change is in the first tokens? | **ahead** of Semble at 1,000, 2,000, 4,000 and 8,000 tokens |
| Who calls whom? | **ahead** of Repowise and codegraph on average in nine of nine languages, in 47 of 50 projects |
| First answer in a project that is new to it, memory | **ahead** of Semble on every size |
| Later answers | **behind** Semble on small and middle projects, ahead on a large one |
| Short questions in plain words | **level** with Semble |

## Which file does a bug report want changed?

1,148 reports of 210 projects: all of SWE-bench Multilingual, SWE-bench Lite and Loc-Bench whose commits still exist. The text of the report is the question. The
truth is the set of files that its fix edited, tests left out. Each project stands at the commit before the fix and is indexed from nothing. The order of files had been
frozen before these sets were opened, and was not changed after.

| | Codaris | Semble 0.9.2 | Difference, 95% interval |
|---|---:|---:|---:|
| A right file comes first | **64.0%** | 37.7% | +26.3 [+22.8, +30.1] |
| ... is among the first 5 | **84.3%** | 64.5% | +19.8 [+16.1, +24.1] |
| ... is among the first 10 | **89.3%** | 74.0% | +15.3 [+12.6, +19.0] |
| All files of the fix are among the first 10 | **82.9%** | 66.4% | +16.6 [+13.6, +20.4] |

On the 299 reports of SWE-bench Multilingual the cheap baselines ran too: BM25 over files names a right file first in 18.4%, ripgrep for the rare words of the report in 15.4%,
Semble in 33.4%, Codaris in 60.2%.

118 of the reports are of projects that Codaris was tuned on with other reports. On the 1,030 of projects that were never used, a right file comes first in 64.7% (Semble 37.9%).

By language, a right file first:

| | Reports | Codaris | Semble | | Reports | Codaris | Semble |
|---|---:|---:|---:|---|---:|---:|---:|
| Java | 43 | **72.1%** | 46.5% | Rust | 46 | 52.2% | 37.0% |
| Ruby | 44 | **70.5%** | 36.4% | Go | 41 | **48.8%** | 12.2% |
| C | 43 | **67.4%** | 37.2% | TypeScript | 18 | **44.4%** | 16.7% |
| Python | 840 | **65.5%** | 39.2% | JavaScript | 28 | **42.9%** | 14.3% |
| PHP | 43 | **65.1%** | 48.8% | C++ | 2 | too few | |

In bold where the interval lies above zero. Kotlin and C# are in none of these sets.

Compared with the state before this round, the same reports went from 58.7% to 64.0% (+5.3 [+3.5, +7.1]). Rust went from 58.7% to 52.2%, 46 reports, interval [−17.7, +4.7].

## How much of the change is in the first tokens?

The same reports. An answer is read from its top until the budget is used up. Tokens are those of the o200k vocabulary.

| Budget | A changed line is shown | | Files of the fix that are named | |
|---:|---:|---:|---:|---:|
| | Codaris | Semble | Codaris | Semble |
| 1,000 | **43.0%** | 17.6% | **84.2%** | 57.5% |
| 2,000 | **51.7%** | 21.0% | **87.5%** | 65.0% |
| 4,000 | **62.5%** | 24.1% | **87.7%** | 72.7% |
| 8,000 | **69.0%** | 29.4% | **87.7%** | 78.9% |

## Who calls whom?

475,297 calls of 50 open projects, each bound by the language's own compiler, or seen while the tests ran (Ruby). A tool's graph was read from its own database, so that no display limit
counts against it. The table shows F1, and recall / precision behind it, as the mean over projects.

| Language | Projects | Calls | Codaris | Repowise 0.66 | codegraph 1.6.7 |
|---|---:|---:|---:|---:|---:|
| Go | 5 | 12,153 | **99.7** (99 / 100) | 88.4 (81 / 98) | 98.4 (97 / 100) |
| C | 3 | 41,153 | **99.7** (99 / 100) | 98.5 (97 / 100) | 98.9 (98 / 100) |
| PHP | 6 | 49,288 | **99.4** (100 / 99) | 97.2 (97 / 98) | 76.4 (63 / 99) |
| Java | 4 | 115,790 | **99.4** (99 / 100) | 99.2 (99 / 100) | 82.0 (71 / 98) |
| Kotlin | 6 | 115,390 | **98.8** (98 / 99) | 89.4 (82 / 99) | 71.5 (58 / 94) |
| Rust | 11 | 60,414 | **98.6** (98 / 99) | 97.5 (96 / 99) | 91.8 (87 / 97) |
| C# | 4 | 37,897 | **98.0** (97 / 99) | 96.0 (93 / 99) | 55.6 (40 / 94) |
| C++ | 4 | 15,303 | **96.6** (94 / 100) | 86.3 (77 / 99) | 86.5 (80 / 94) |
| Ruby | 7 | 27,909 | **82.7** (80 / 87) | 46.9 (32 / 91) | 50.2 (35 / 96) |

Repowise is ahead by up to half a point in three projects: jackson-core, Mockito and Catch2. **Codaris was improved on most of these projects, the others were not.** The fair part is
twelve projects on which nothing was tuned: five that were scored here for the first time, with that first score, and seven whose errors nobody has read.

| First scored here | Codaris, first look | Codaris, now | Repowise | codegraph |
|---|---:|---:|---:|---:|
| just (Rust) | 99.2 | **99.6** | 98.3 | 90.6 |
| regex (Rust) | 98.4 | **99.1** | 98.2 | 94.5 |
| axum (Rust) | 96.3 | **96.0** | 95.7 | 87.9 |
| chi (Go) | 99.5 | **99.5** | 77.1 | 99.0 |
| fzf (Go) | 98.7 | **99.5** | 93.3 | 97.4 |

| Errors never read | Codaris | Repowise | codegraph |
|---|---:|---:|---:|
| Twig (PHP) | **99.5** | 97.4 | 70.6 |
| PHP-Parser (PHP) | **99.3** | 92.7 | 59.9 |
| Slim (PHP) | **99.8** | 99.2 | 79.8 |
| ktlint (Kotlin) | **99.0** | 76.8 | 64.3 |
| Exposed (Kotlin) | **97.4** | 82.2 | 66.7 |
| rack (Ruby) | **75.0** | 50.0 | 27.9 |
| optparse (Ruby) | **87.3** | 38.8 | 31.1 |

First looks count call by call, the other columns as above. TypeScript, JavaScript and Python were measured in 0.4.0 against tsc and pyright, on projects kept apart: callers F1 99, best rival 96
([table](benchmarks-before-0.5.md#3-static-call-graphs-multi-hop-paths--compiler-oracle-accuracy)).

## How long does one wait, and what does it take?

Both tools as the MCP server an agent talks to. 20 bug reports, three rounds each, in turn, nothing else running.

| | Files | First answer, index included | | Later answers, median | | Peak memory | |
|---|---:|---:|---:|---:|---:|---:|---:|
| | | Codaris | Semble | Codaris | Semble | Codaris | Semble |
| Flask | 236 | **0.14 s** | 2.6 s | 27 ms | **6 ms** | **40 MB** | 245 MB |
| GitHub CLI | 1,727 | **1.2 s** | 4.7 s | 100 ms | **27 ms** | **92 MB** | 475 MB |
| Redis | 1,963 | **2.0 s** | 5.8 s | 203 ms | **112 ms** | **159 MB** | 669 MB |
| Kubernetes | 32,133 | **18.7 s** | 34.1 s | **318 ms** | 350 ms | **339 MB** | 4,845 MB |

The slowest answers (95th percentile) are 31, 124, 242 and 421 ms for Codaris, and 13, 77, 467 and 938 ms for Semble. After an edit in a project of 50,000 files the next answer takes 200 ms.

## Short questions in plain words

Semble's own published questions, scored by its own rules (NDCG@10). On the 832 questions of 42 projects that never decided anything about Codaris it reaches 83.9 and Semble 82.7: level,
+1.3 [−1.0, +3.4]. On the 419 others, where two versions of Codaris were compared, 83.5 against 80.5. Semble has a small model of word meanings and Codaris has none: a question that
shares no word with the code is a guess for Codaris.

## Does it hold?

Odd and damaged files, empty projects, edits while asking, branch switches, a kill in the middle of indexing, several clients at once, tiny and huge budgets, links out of the project, damaged
indexes and 50,000 files: [ten kinds of trouble](../validation/harness/robustness.py), run in CI on Windows, macOS and Linux for every change.

## Run it yourself

```sh
python validation/harness/issue_benchmark.py --help      # reports against any tool
python validation/harness/referees/rivals.py --help      # call graphs; referees and what they need are in referees/README.md
python validation/harness/speed_rivals.py --help
python validation/harness/robustness.py --help
```

If a number does not hold for you, [tell us](https://github.com/brutalstein/codaris/issues/new/choose). [Ideas that were tried](engineering/TRIALS.md) on the order of files and lines are listed
with their scores, also the ones that failed.
