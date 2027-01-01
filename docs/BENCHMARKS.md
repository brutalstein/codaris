# Benchmarks

What Codaris 0.5.0 was measured on, against whom, and where it is ahead, level or behind. The question, the measures and the rule for a claim were
[written down before](engineering/MEASURING_BAR_20261230.md) the numbers. *Ahead* means that the 95% interval of the difference lies above zero. For calls it
only means the higher mean: three projects to a language are too few for an interval.

Everything ran on one Linux machine (4 cores, 15 GB) from 2026-12-30 to 2027-01-01. Raw results: [real issues](../validation/results/20261231-real-issues/NOTE.md),
[calls](../validation/results/20270101-calls/RESULTS.md), [speed](../validation/results/20261231-rivals/NOTE.md). Results of earlier versions are [kept as they were](benchmarks-before-0.5.md).

| Question | Codaris is |
|---|---|
| Which file does a bug report want changed? | **ahead** of Semble, BM25 and ripgrep |
| How much of the change is in the first tokens? | **ahead** of Semble at 1,000, 2,000, 4,000 and 8,000 tokens |
| Who calls whom? | **ahead** of Repowise and codegraph in nine of twelve languages, **behind** in C, Java and Rust, in projects nobody had looked at |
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
| 1,000 | **43.0%** | 17.6% | **84.0%** | 57.5% |
| 2,000 | **51.7%** | 21.0% | **87.2%** | 65.0% |
| 4,000 | **62.5%** | 24.1% | **87.4%** | 72.7% |
| 8,000 | **69.0%** | 29.4% | **87.4%** | 78.9% |

## Who calls whom?

The number of links from a function to the definition it calls that a tool finds and gets right. What is right says the language's own compiler or analyser, or for Ruby the
running tests. Only the exact definition counts: another function of the same name, an overload too, is wrong. A tool's graph was read from its own database, so that no
display limit counts against it. The tables show F1, and recall / precision behind it, as the mean over projects.

**Projects nobody had looked at.** 36 projects, about 103,000 links, named in writing before they were cloned and scored once with a frozen build. Ahead in 9 of 12 languages, behind
codegraph in C and behind Repowise in Java and Rust:

| Language | Projects | Codaris | Repowise 0.66 | codegraph 1.6.7 |
|---|---:|---:|---:|---:|
| C | 3 | 93.0 (88 / 100) | 97.7 (97 / 98) | **98.4** (98 / 98) |
| C# | 3 | **97.7** (97 / 98) | 93.1 (88 / 99) | 63.5 (66 / 66) |
| C++ | 3 | **95.6** (94 / 97) | 82.5 (77 / 92) | 85.3 (82 / 89) |
| Go | 3 | **100.0** (100 / 100) | 87.1 (78 / 100) | 99.3 (100 / 99) |
| Java | 3 | 98.9 (99 / 99) | **99.9** (100 / 100) | 90.9 (87 / 95) |
| JavaScript | 3 | **95.4** (100 / 92) | 64.1 (51 / 97) | 75.9 (74 / 89) |
| Kotlin | 3 | **90.4** (86 / 97) | 86.5 (80 / 99) | 80.7 (79 / 83) |
| PHP | 3 | **99.5** (99 / 100) | 98.7 (99 / 99) | 84.3 (76 / 95) |
| Python | 3 | **99.5** (100 / 99) | 98.2 (97 / 99) | 91.9 (88 / 97) |
| Ruby | 3 | **80.3** (76 / 86) | 42.0 (31 / 89) | 71.7 (61 / 93) |
| Rust | 3 | 93.5 (91 / 96) | **94.6** (92 / 97) | 86.8 (82 / 93) |
| TypeScript | 3 | **96.7** (95 / 99) | 68.8 (53 / 100) | 89.6 (83 / 99) |

Three projects per language are few. One that goes wrong moves a mean by several points, as json-c did in C. This was the third such set. In the first look at the first
(66 projects) Codaris was ahead in 7 of 12 languages, in the second (36 projects) in 5. What each set showed was mended before the next one was named.
[Every project of all three, with the raw data](../validation/results/20270101-calls/RESULTS.md).

**Projects Codaris was improved on.** The three sets above, scored again after the mends, and 82 older projects: 220 in all. This shows what is possible now, not what an
unknown project gives:

| Language | Projects | Codaris | Repowise 0.66 | codegraph 1.6.7 |
|---|---:|---:|---:|---:|
| C | 12 | **98.8** (98 / 99) | 87.3 (85 / 93) | 94.3 (95 / 94) |
| C# | 13 | **97.9** (98 / 98) | 95.8 (93 / 99) | 66.8 (60 / 79) |
| C++ | 13 | **93.5** (92 / 96) | 85.8 (80 / 94) | 84.8 (81 / 90) |
| Go | 14 | **99.9** (100 / 100) | 89.8 (83 / 98) | 98.5 (98 / 99) |
| Java | 13 | 99.4 (99 / 99) | **99.8** (100 / 100) | 88.6 (84 / 95) |
| JavaScript | 17 | **97.1** (97 / 98) | 79.4 (70 / 96) | 83.4 (77 / 97) |
| Kotlin | 15 | **95.8** (95 / 97) | 87.8 (81 / 98) | 78.3 (74 / 84) |
| PHP | 15 | **99.5** (99 / 100) | 97.7 (98 / 97) | 90.0 (86 / 94) |
| Python | 41 | **99.3** (99 / 100) | 95.2 (94 / 96) | 92.9 (91 / 96) |
| Ruby | 16 | **83.8** (79 / 90) | 47.4 (34 / 84) | 66.4 (53 / 91) |
| Rust | 20 | **97.9** (98 / 98) | 97.1 (96 / 99) | 90.3 (87 / 94) |
| TypeScript | 31 | **98.5** (98 / 99) | 75.3 (66 / 95) | 88.1 (83 / 94) |

Behind Repowise in Java by less than half a point, and behind one of the two in 29 single projects, most of them by less than one point.
[Scores of every project](../validation/results/20270101-calls/improved-on.json).

An earlier table on this page, never released, said "ahead in nine of nine languages". Its rule was too kind: another function of the right name in the right folder counted as
right, and the places that were asked came from Codaris's own list of functions. Both are gone, and the rule is the same for every tool.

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
