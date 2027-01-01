# What decides whether Codaris is best, written before the trials

Written 2026-12-30, before any ranking trial of this round and before any set below was scored. Results are filled in as they come; the bar stays.
A change to this page after that date only fills in a result or adds a set, and says so at the end.

## Questions and measures

| Question | Measure | Set |
|---|---|---|
| Which files does a reported problem want changed? | hit@1, hit@5, all fixed files in the first 10, MRR@10, per language | A |
| What does the answer cost? | share of the fixed files, and of the changed functions, inside the first 1k, 2k, 4k and 8k tokens an agent is given; tokens until the first fixed file | A |
| What does this call reach, who calls this? | precision, recall and F1 per language against a compiler or the running program | B |
| How long does one wait? | first index, first question, later questions (median, p95, p99), a question after one edit, after a branch switch | C |
| What does it take? | peak memory, disk, package size | C |
| Does it hold? | the test matrix below, on Windows, macOS and Linux | D |

## Sets

**A, issues.** The report's text is the question, the repository stands at the commit before the fix, the source files that the fix edited are the truth.

- *For tuning*: 351 issues of 24 projects used for 0.5.0, Multi-SWE-bench projects that are in none of the sets below, and pairs collected from PHP, Ruby and Kotlin projects.
- *Held out, never tuned on*: SWE-bench Multilingual (299 issues, 41 projects, 9 languages), SWE-bench Lite (300, Python), Loc-Bench V1 (551, mostly Python, 164 projects).
  Projects that were also used for tuning are scored apart from those that were not (Multilingual 75, Lite 42, Loc-Bench 1). No issue of these sets is read, only scores by language.
- Lite and Loc-Bench are not new to this project: function-level scores on them were published for 0.3 and 0.4, and the older file order was fitted on three projects that are in
  Lite (django, pytest, requests) from other questions. Multilingual was never scored. Each opening in this round is counted below. A choice between two versions is never made on them.

**B, calls.** The projects and referees of the [open-projects](../../validation/results/20261230-open-projects/NOTE.md) and
[language-engines](../../validation/results/20261230-language-engines/NOTE.md) notes. *First look* scores are the honest ones.

**C, speed.** One small (under 200 files), one middle (about 2,000) and one large project (over 10,000) per run, same machine, other work stopped, repeated, order shuffled.

**D, holding up.** Damaged and odd input (broken syntax, binary, huge lines, wrong encodings, links, deep nesting), edits while asking, branch switches, killed in the middle of
indexing, full disk, read-only project, several clients at once, budgets from tiny to huge, projects of one file and of 50,000.

## Against whom

Every tool gets the same questions on the same machine at its default settings, in every language it says it supports; where it needs a project prepared, that time is counted.

- plain BM25 over files and `ripgrep` for the report's rare names: what costs nothing to have
- Semble, Repowise, and the graph servers that install and run offline (`codebase-memory-mcp`, `codegraph`, if they do); reasons are given where one does not run
- published scores of methods with trained models (SweRank, LocAgent, Agentless) are quoted as published, not as measured here

## When a claim may be made

- *Leads*: the 95% interval of the difference (paired bootstrap, whole projects drawn) lies above zero. *Behind*: below. Otherwise *level*.
- Claims are made per measure and language, never "best" as a whole unless Codaris leads or is level on every row and behind on none.
- One gain is not bought silently with another loss: a trial records accuracy, tokens, time, memory and disk, and a worse one is written down with the reason for keeping it.
- Where a lead would need something heavier, such as a trained model or a slower question, the numbers go to the owner of the project, who decides.

## Openings of the held-out sets

| Set | Opened | For |
|---|---|---|
| Multilingual, Lite, Loc-Bench | 2026-12-31, once, at commit 8633494 | The final score of this round. The ranking was frozen before; what comes out changes no weight. |

## Result

2026-12-31. Tables: [BENCHMARKS.md](../BENCHMARKS.md).

| Question | Against | Codaris |
|---|---|---|
| Files of a report | Semble, BM25, ripgrep | leads on every measure; by language leads in eight of nine, level in Rust (C++ has two reports) |
| What the answer costs | Semble | leads at 1k, 2k, 4k and 8k tokens |
| Calls | Repowise, codegraph | leads in nine of twelve languages in projects nobody had looked at; behind codegraph in C, behind Repowise in Java and Rust (2027-01-01, exact definitions only) |
| Waiting | Semble | leads on the first answer; behind on later answers in small and middle projects, leads in a large one |
| What it takes | Semble | leads: 4 to 14 times less memory |
| Holds | – | all ten parts, on three systems |

By the rule above this is no "best" as a whole: three languages are behind in calls, and later answers are slower than Semble's in small and middle projects.

Added after the first writing: Semble's own questions (832 kept apart, opened once at the end of the round: level), and the projects just, regex, axum, chi and fzf for calls.
