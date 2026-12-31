# Trials

Every idea that was tried on ranking and binding since 2026-12-30, one at a time, with its number; those that failed too. Tuning sets only
([the bar](MEASURING_BAR_20261230.md)). Kept ones are in the code. Trials 10 to 16 are scored on real issues of SWE-rebench-V2 (Nebius, CC-BY-4.0) from up to
1,805 projects, none of which is in a measuring set, and cross-validated by project.

| # | Idea | From | Set | Before | After | Cost | Kept |
|---|---|---|---|---:|---:|---|---|
| 1 | Ruby: unknown receiver bound by a name that one definition has | own | calls of 5 Ruby projects | – | right for 370 of 756 | none | no |
| 2 | Ruby: `<<` and `[]=` say what a place holds only where it is a list or a hash already | own | F1, REXML / csv | 90.7 / 94.1 | 93.7 / 96.7 | none | yes |
| 3 | Ruby: values of a hash told apart by key | own | F1, rdoc / csv | 97.4 / 96.7 | 97.3 / 96.8 | none | yes |
| 4 | Kotlin: unwritten types once at joining, not on demand | own | Exposed, all calls | 23 s | 5 s | none | yes |
| 5 | Map: files of a bound language linked by the names they write | own | called files found, 16 projects | 0 | 46–98 % | 0.06–1.2 s a map | yes |
| 6 | Map: of a C# type in several parts, the file with its name; types nested in the file's own | own | same, Dapper / Newtonsoft | 43.8 / 60.5 | 71.2 / 85.1 | none | yes |
| 7 | Map: free functions of Kotlin | own | same, detekt / Moshi | 66.1 / 81.9 | 96.2 / 92.7 | none | yes |
| 8 | Map: `require` of Ruby | own | same, rack / minitest | 49.4 / – | 60.6 / 56.2 | none | yes |
| 9 | Ruby: values followed only once calls are bound, not for the map | own | time of rdoc's map | 2.4 s | 0.4 s | none | yes |
| 10 | Order of files: the 22 file signals fitted again on eleven languages | own | hit@1, 769 issues | – | +0.1 | none | no |
| 11 | Order of files: nine more signals | own | hit@1, same | – | +1.0 [−0.4, +2.6] | small | in 15 |
| 12 | Order of functions: all weights and trees fitted again on eleven languages | own | function hit@1 / @5, 3,959 issues | 43.6 / 71.0 | 43.9 / 70.9 | none | no |
| 13 | Order of files: small trees over the file signals alone | LightGBM | hit@1 / @5, 4,318 issues | 57.6 / 84.4 | 60.5 / 85.7 | small | in 15 |
| 14 | Order of files: linear over the file signals and what the functions of a file say | own | same | 57.6 / 84.4 | 61.9 / 86.4 | none: both are worked out already | in 15 |
| 15 | Order of files: small trees over both | own | same; by best function 60.6 / 85.4 | 57.6 / 84.4 | 62.4 / 87.2 | small | yes |
| 16 | Order of functions pulled towards the order of files | own | function hit@1 / @5 | 43.6 / 71.0 | 43.0 / 67.4 | none | no |
| 17 | 15, in the program | own | `context`, hit@1 / MRR: 651 tuning issues of 46 projects | 69.3 / 76.4 | 72.0 / 79.0 (+2.8 [+0.6, +4.9]) | 0.01 s a question | yes |
| | | | the same, 195 issues of 21 other projects | 55.9 / 66.4 | 67.2 / 74.6 (+11.3 [+7.7, +15.6]) | | |
| 18 | Similarity of a report and the source of a function by a static embedding (`blink-code-16M-int8`, 17.6 MB, MIT) as further signals | Semble | function MRR, 1,932 issues | 55.8 | 56.6 (+0.9 [+0.1, +1.7]); files +0.6 [−0.1, +1.4] | a 17.6 MB model, longer indexing | no: too little for its size |
| 19 | One-line questions: order of files as for a report (15) | own | `context`, hit@1, 549 titles / NDCG@10, 419 questions of Semble's `dev` | 53.2 / 83.8 | 57.7 / 80.6 | 0.05 s | no: loses on questions how something works |
| 20 | One-line questions: half the plain order, half 15 | own | same | 53.2 / 83.8 | 56.6 / 83.4 (+3.5 [+0.9, +6.3] / −0.4 [−1.1, +0.3]) | 0.05 s | yes |
| 21 | 20 with a third instead of a half | own | same | 53.2 / 83.8 | 55.0 / 83.6 | 0.05 s | no |
| 22 | 20, and all of 15 where a word such as "fails" or "should" tells a change | own | same | 53.2 / 83.8 | 56.6 / 83.5 | 0.05 s | no: a word list for nothing |
| 23 | Lines to show: the chance of a segment also from the likeliest function on it, fitted on changed functions | own | which lines of a fixed file: AUC, 490 issues | 0.64 | 0.86 | none: already worked out | in 27 |
| 24 | 23 in the program, one region a file | own | issues with a changed line shown at 1k / 4k / 8k tokens, 195 issues | 39.5 / 63.6 / 71.3 | 44.6 / 56.4 / 59.5 | none | no: starves large budgets |
| 25 | 24 with a lower floor for a further line | own | same | 39.5 / 63.6 / 71.3 | 44.6 / 59.5 / 65.6 | none | no |
| 26 | 25 with up to four regions a file | own | same | 39.5 / 63.6 / 71.3 | 45.6 / 63.1 / 69.2 | none | in 27 |
| 27 | 26 with the mean of the old weights and those of 23 | own | same; share of changed lines 16.4 / 38.4 / 52.0 | 39.5 / 63.6 / 71.3 | 43.4 / 67.0 / 73.6 (+4.4 / +4.4 / +2.7); lines 20.6 / 40.6 / 50.0 | none | yes |
| 28 | Weights of 27 found by a search over half of the projects | own | other half, simulated, mean of all budgets | 51.8 / 50.0 | 53.4 / 48.3 | none | no: does not carry over |
| 29 | 27 and 20 for one-line questions | own | same as 24 at 1k / 4k, titles only | 30.3 / 54.9 | 37.4 / 59.0 (+7.2 [+2.4, +13.1] / +4.1 [−0.4, +9.1]) | 0.05 s | yes |
| 30 | Order of files also from the project's history: how often and how lately a file changed, and past commits that read like the report | bug localisation literature | hit@1 / @5 / MRR of our first 20 files, 713 issues of 49 projects, by project | 71.9 / 88.9 / 78.9 | 71.9 / 89.5 / 79.2 (hit@1 +0.0) | reading the whole history at indexing | no: where the first file is wrong, history has the right one first in 11 of 200 |
| 31 | Small budgets: at least 80 tokens for further files by name, instead of a 25th of the budget | own | fixed files named / issues with a changed line shown at 1k tokens, 157 issues | 73.6 / 47.1 | 77.3 / 46.5 (+3.7 [+1.1, +6.5] / −0.6 [−1.9, +0.0]) | none | yes |
| 32 | The same with 130 tokens | own | same | 73.6 / 47.1 | 80.3 / 45.9 (+6.8 [+3.0, +11.2] / −1.3 [−3.6, +1.2]) | none | no: takes lines |
