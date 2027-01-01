# Calls, speed and short questions beside other tools

2026-12-31, Linux, 4 cores, 15 GB. Repowise 0.66.0, codegraph 1.6.7, Semble 0.9.2, each at its default settings, without a language model.

## Calls (replaced)

**Do not quote these.** The rule was too kind to Codaris: another function of the right name in the right folder counted as right, and the places that were asked came from
Codaris's own list of functions. Kept for the record; [the results of 2027-01-01](../20270101-calls/RESULTS.md) replace them.

[`calls.json`](calls.json): 50 projects, 475,297 calls, with revisions. Referees: [referees/README.md](../../harness/referees/README.md); comparison:
[`rivals.py`](../../harness/referees/rivals.py). The table that was made of them is no longer shown.

- `first_seen_in_this_round`: just, regex, axum, chi and fzf. Their first scores, call by call: 99.2, 98.4, 96.3, 99.5, 98.7.
- `errors_read: false`: only scores of these projects were ever looked at.
- Another function of the right name in the right folder (an overload, the twin for another platform) counts as right for every tool; `strict_precision` counts it as wrong. There Codaris
  loses more than the others in C# and in Koin, because it names every overload that may be meant where it cannot tell them apart.
- Referees see a project without its libraries. What they cannot bind is not judged.
- Ruby is judged only where the project's tests run.
- Repowise was given the projects without their git history. It runs git for every file, and calls do not come from there.
- cobra was left out: gopls bound nothing there without its modules.

What this round changed for Codaris, F1 call by call: rayon 92.9 → 97.5, clap 95.6 → 98.8 (of which 1 is attributes that the referee had taken for calls), serde_json 95.4 → 95.9, redis 98.9 → 99.7,
fzf 98.7 → 99.5, gin 99.3 → 99.9.

## Speed

[`speed.json`](speed.json), by [`speed_rivals.py`](../../harness/speed_rivals.py): both tools as MCP servers, 20 bug reports in turn, three rounds, nothing else running. Kubernetes was asked
the reports of GitHub CLI. Semble's model was on disk already.

## Short questions

Semble's published questions at its commit `b470e83`, NDCG@10 by its own rules:

| | Questions | Codaris | Semble | Difference |
|---|---:|---:|---:|---:|
| Projects kept apart | 832 | 83.9 | 82.7 | +1.3 [−1.0, +3.4] |
| Projects used to compare versions | 419 | 83.5 | 80.5 | +2.9 [+1.1, +4.8] |
