# PHP, Kotlin and Ruby: is a call bound to the definition it reaches?

2026-12-30, Linux, 4 cores. Referees and scorer: [`validation/harness/referees`](../../harness/referees/README.md). Revisions, counts and every score:
[`calls.json`](calls.json). No Codaris release before this bound any call of these languages.

**First look** is the score of the first run on a project, before any of its misses was read: the honest guess for a project of yours.
Projects without one were worked on from the start. *Unopened*: only its score was ever looked at, never a miss.

| | Project | Calls judged | First look, F1 | Now, P / R / F1 |
|---|---|---:|---:|---:|
| PHP | monolog | 3,843 | – | 99.5 / 99.8 / 99.7 |
| | guzzle | 8,483 | – | 97.8 / 99.9 / 98.8 |
| | Composer | 20,730 | 97.7 | 99.1 / 98.9 / 99.0 |
| | Twig *(unopened)* | 10,528 | 99.2 | 99.9 / 99.0 / 99.4 |
| | PHP-Parser *(unopened)* | 4,192 | 98.8 | 98.2 / 99.6 / 98.9 |
| | Slim *(unopened)* | 1,633 | 100.0 | 99.9 / 99.9 / 99.9 |
| Kotlin | Moshi | 1,914 | – | 99.2 / 98.9 / 99.0 |
| | Detekt | 14,811 | – | 99.8 / 99.1 / 99.5 |
| | OkHttp | 29,132 | 86.5 | 99.9 / 99.2 / 99.5 |
| | Koin | 12,479 | 85.2 | 99.2 / 98.8 / 99.0 |
| | ktlint *(unopened)* | 10,661 | 98.5 | 100.0 / 97.5 / 98.7 |
| | Exposed *(unopened)* | 48,200 | 96.3 | 98.8 / 94.6 / 96.7 |
| Ruby | rake | 2,830 | – | 99.0 / 93.0 / 95.9 |
| | rdoc | 11,788 | – | 98.8 / 95.9 / 97.3 |
| | REXML | 3,986 | 86.4 | 94.8 / 92.7 / 93.7 |
| | csv | 1,762 | 93.8 | 97.6 / 96.0 / 96.8 |
| | minitest | 2,078 | 77.7 | 95.7 / 73.2 / 83.0 |
| | rack *(unopened)* | 5,842 | 90.7 | 95.6 / 90.7 / 93.1 |
| | optparse *(unopened)* | 692 | 90.8 | 100.0 / 88.2 / 93.7 |

What the numbers do not say:

- The PHP and Kotlin referees run without the projects' libraries. A call into a library counts as "not of the project" for both sides.
- The Ruby referee sees only lines that the projects' own tests run, and what ran, not what could. Most judged calls of small projects stand in tests.
- Ruby code that writes code as text (`class_eval "def …"`), as rake's `FileList` and minitest's expectations do, is not followed. Nor are values that a
  method puts into a hash it was handed. Rails was not measured.
- A Ruby call on something nothing is known about stays `unresolved`.

## Links between files

The map (`codaris architecture`) links a file to the files whose types, functions or headers it names. The referees above say which files a file calls
into; the table has how many of those pairs the map holds. What is missing is mostly a call on a value whose type the file never writes. C and C++ are
linked by `#include`, so to the header and not to the file with the body; they are not judged this way.

| Language | Project | Links | Called files in the map | Links with a call | Time |
|---|---|---:|---:|---:|---:|
| Java | gson | 1,372 | 98.2 % of 896 | 64 % | 246 ms |
| Java | mockito | 4,182 | 83.4 % of 2,699 | 54 % | 382 ms |
| Java | jackson-core | 2,431 | 69.5 % of 2,114 | 60 % | 395 ms |
| Kotlin | moshi | 500 | 92.7 % of 177 | 33 % | 163 ms |
| Kotlin | ktlint | 1,803 | 97.2 % of 1,053 | 57 % | 343 ms |
| Kotlin | detekt | 5,164 | 96.2 % of 2,419 | 45 % | 527 ms |
| C# | Dapper | 378 | 71.2 % of 267 | 50 % | 264 ms |
| C# | Newtonsoft.Json | 4,479 | 85.1 % of 2,205 | 42 % | 1193 ms |
| C# | serilog | 3,372 | 82.3 % of 1,709 | 42 % | 533 ms |
| C# | Polly | 2,539 | 57.1 % of 1,492 | 34 % | 591 ms |
| PHP | composer | 3,109 | 78.9 % of 2,885 | 73 % | 544 ms |
| PHP | Slim | 365 | 87.8 % of 205 | 49 % | 77 ms |
| PHP | guzzle | 551 | 88.0 % of 351 | 56 % | 353 ms |
| Ruby | rake | 227 | 50.6 % of 243 | 54 % | 64 ms |
| Ruby | rdoc | 1,060 | 46.2 % of 929 | 40 % | 357 ms |
| Ruby | rack | 314 | 60.6 % of 348 | 67 % | 161 ms |

A link without a call is no error: a type can be named in a field, a parameter or an `import`.

## Tried and dropped

| Idea | Result |
|---|---|
| Ruby: bind an unknown receiver by a method name that only one definition of the project has | Right for 370 of 756 such calls (rake 5 of 33, REXML 6 of 75, csv 0 of 57). Not used: a guess that is wrong half of the time is no answer. |
| Ruby: let `list << item` say that `list` is a list | Broke operators of the project's own classes: csv 94.1, REXML 90.7. Asked only of places that already hold a list or a hash: 96.7 and 93.7. |
| Ruby: tell the values of a hash apart by key | rdoc +0.0, csv +0.1; kept, because `options[:x]` is how options reach a class, and it costs nothing measurable. |
| Kotlin: work out unwritten types whenever they are asked for | 23 s on Exposed, because each asks for others again. Worked out once while files are joined: 5 s, same answers. |

## Time

Reading all declarations and joining them, then binding every call of every file (a question binds only the files that write the name):

| Project | Files | Read and join | Bind everything |
|---|---:|---:|---:|
| rubocop (Ruby) | 1,813 | 2.3 s | 2.3 s |
| rdoc (Ruby) | 206 | 1.6 s | 0.8 s |

## Does it hold?

`validation/harness/robustness.py`, 31 December, 4 cores (`robustness.json`). After each part the answers are compared with those of an
index made from nothing.

| Part | What happens | Result |
|---|---|---|
| Odd input | 12 languages, each cut short, reversed in order, packed on one line, nested 20,000 deep, noise, wrong encodings; odd names, links out of the project, a pipe | held |
| Edits | 120 edits, moves and deletions, each asked about at once | held, slowest 14 ms |
| Branches | 240 files, 12 switches | held, slowest 31 ms |
| Kills | 14 while indexing | held |
| Clients | 6 servers, 216 questions, files changing all the while | held |
| Budgets | 48 answers at 200 to 8,000 tokens | none over its budget |
| No room, read-only | index cannot grow; project cannot be written to | said so; held |
| Damaged index | bytes changed or cut off | never a crash, always told with what to do |
| 50,000 files | small files of 12 languages | indexed in 3.6 s, question 11 ms, after an edit 200 ms |

The first run found four faults, all fixed: an answer from before an edit made a moment ago, a wait of up to 48 s for a packed file, one
unreadable file that ended the whole indexing, and a damaged index told without what to do about it.
