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
