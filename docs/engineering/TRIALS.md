# Trials

Every idea that was tried on ranking and binding since 2026-12-30, one at a time, with its number; those that failed too. Tuning sets only
([the bar](MEASURING_BAR_20261230.md)). Kept ones are in the code.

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
| 10 | Order of files: the 22 file signals fitted again on ten languages | own | hit@1, 769 issues, by project | – | +0.1 | none | no |
| 11 | Order of files: nine more signals | own | hit@1, same | – | +1.0 [−0.4, +2.6] | small | open |
