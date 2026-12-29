# Open projects: real issues, five compilers, and an index that broke

Measured on 2026-12-29/30 on one Linux x64 cloud machine (4 cores, 15 GB). "Before" is `main` at `8e570c4`; "after" is the change this note
comes with. Nothing here was run on Windows or macOS, and no language model took part.

## 1. Which files does a real issue want changed?

The recipe of SWE-bench, on projects of our own choice: a merged pull request that closes an issue in words; the text of the issue is the
question, the repository at the parent of the fix is searched, and the source files that the fix edited (tests left out) are the answer.
[`issues.json`](issues.json) lists the 472 issues of 33 projects (the newest 15 of each, or all there were) in Rust, Go, Java, C, C++, C#,
TypeScript, JavaScript and Python. Nine projects (121 issues) were free to look at while the change was written; 24 (351 issues) were for the score.
Every tool saw the same text. `bm25` is the plain file retriever of the SWE-bench paper with identifiers split; `rg` counts the rarest names of the
report. Semble and Repowise are missing: the machine could not reach the hosts their models come from.

| 351 issues, 24 projects | hit@1 | hit@5 | hit@10 | recall@10 |
|---|---:|---:|---:|---:|
| `codaris locate`, before | 63.2 | 82.9 | 86.0 | 75.1 |
| **`codaris locate`, after** | **67.2** | **89.2** | **92.6** | **81.8** |
| `codaris context`, before | 61.0 | 78.3 | 84.9 | 74.4 |
| **`codaris context`, after** | **65.2** | **84.3** | **91.7** | **81.6** |
| `bm25` | 36.8 | 70.9 | 80.3 | 68.8 |
| `rg` | 29.1 | 58.1 | 69.2 | 58.9 |

By language and split: [`issues-score.txt`](issues-score.txt). Where the gain is from:

- C++ (45 issues): `context` hit@1 44.4 → 68.9. Files above 512 KiB were left out without a word; `httplib.h` is one, so 14 of the 15
  issues of `cpp-httplib` could not be answered. Macros around declarations hid classes from the outline.
- 15 of the 472 issues failed or came back empty before, in C++, Go, Python and JavaScript projects, because the index was damaged (section 3).
- Java, C#, Rust, TypeScript and JavaScript: no change, and none was expected. Rust is the weakest at 48.9 hit@1.

Read it with care: three regressions seen on `Catch2`, a scored project, were looked into and led to C macros being listed as symbols. Without that
step C++ `locate` had 68.9 hit@1 in place of 71.1, and `context` 73.3 in place of 68.9.

## 2. Is a call bound to the definition that a compiler binds it to?

Every call that the compiler resolves to a function of the project, against what `codaris-semantics` says of the same place.
Truth: javac (Tree API), Roslyn, and clang 18 (`libclang`) with each project's own build settings or a hand-written list of files.
Before the change none of these languages was bound at all.

| | Project | First look, F1 | Now, P / R / F1 |
|---|---|---:|---:|
| Java | gson | 97.5 | 99.2 / 98.6 / 98.9 |
| | jackson-core *(errors never looked at)* | 97.6 | 100.0 / 99.7 / 99.8 |
| | mockito | 96.6 | 99.6 / 98.9 / 99.3 |
| | jackson-databind | 92.5 | 99.9 / 98.5 / 99.2 |
| C# | Dapper | 96.7 | 99.7 / 96.4 / 98.0 |
| | serilog | 91.1 | 99.4 / 94.3 / 96.8 |
| | Polly | 95.3 | 98.8 / 97.9 / 98.4 |
| | Newtonsoft.Json | 87.0 | 95.0 / 98.7 / 96.8 |
| C | zstd | 95.2 | 99.7 / 98.5 / 99.1 |
| | redis *(errors never looked at)* | 98.9 | 99.7 / 98.1 / 98.9 |
| | jq *(errors never looked at)* | 99.4 | 99.3 / 99.6 / 99.4 |
| C++ | fmt | 41.6 | 95.0 / 91.6 / 93.2 |
| | Catch2 | 78.1 | 97.2 / 90.0 / 93.4 |
| | nlohmann/json | 41.3 | 96.7 / 88.0 / 92.2 |
| | cpp-httplib *(errors never looked at)* | 98.7 | 99.7 / 97.8 / 98.7 |

The first look is the honest guess for a project nobody tuned on. In C++ it ranges from 41 to 99: code full of macros and templates starts low.
A call counts as right too where several overloads are named and the compiler's is among them (`codaris trace` labels those `possible`).
Calls written inside macros, operators and constructors that nobody spells out were not judged.

### The finished command

`codaris trace callers <file:line>` for 80 functions of each project, against all calls the compiler sees. In brackets: with `possible` rows counted.
The last column is a text search for the name followed by a bracket.

| Project | Precision | Recall | F1 | F1 of a text search |
|---|---:|---:|---:|---:|
| gson | 98.3 | 99.3 (99.3) | 98.8 | 31.9 |
| jackson-core | 100.0 | 100.0 (100.0) | 100.0 | 32.3 |
| mockito | 97.7 | 98.9 (98.9) | 98.3 | 13.4 |
| serilog | 91.2 | 94.9 (95.2) | 93.0 | 11.7 |
| Dapper | 96.1 | 67.2 (97.3) | 79.1 | 32.5 |
| Polly | 74.8 | 54.7 (97.6) | 63.2 | 9.0 |
| jq | 90.6 | 96.8 (98.7) | 93.6 | 89.8 |
| redis | 86.2 | 100.0 (100.0) | 92.6 | 87.4 |
| zstd | 91.2 | 93.8 (94.8) | 92.5 | 85.8 |
| cpp-httplib | 74.9 | 94.4 (97.8) | 83.5 | 22.3 |
| Catch2 | 90.2 | 89.4 (90.4) | 89.8 | 39.5 |
| fmt | 82.3 | 76.9 (82.8) | 79.5 | 13.6 |

Precision in C and C++ is understated: a compiler sees one configuration, and calls under another `#ifdef` count as wrong here. C# overloads that differ
only in the lambda they take stay `possible`; Polly is made of them. Each question was a new process with nothing kept from the one before
(0.1 to 1 s, redis 2 to 3 s).

## 3. The index broke after edits

`codaris index` at one commit, then another, as a branch switch does: after 15 commits of `fmt`, `index-check` found the index whole at 2 of them, for
`Catch2` at 7. Searches then failed with "database disk image is malformed". The cause is the `secure-delete` option of SQLite's FTS5, which can be
shown with SQLite alone (3.45.1, and the bundled 3.54.1); Codaris has turned it on since schema 4, so `v0.4.0` is affected. The change no longer uses the option:
45 of 45 commits of `fmt`, `Catch2` and `cli` leave a whole index, and a damaged one is rebuilt on first use. Script: `scripts/index_switch.py`.

## 4. Started outside the project

An MCP client that starts its servers in the home folder or `/` got answers about that folder, or none. With the official Python client (2.3.0) and the real
binaries, 1 of 12 ways to start found the code before and 10 of 12 do now; the last two give no hint which project is open, and the answer now says so
and how to name it ([`mcp-start.txt`](mcp-start.txt)). That client also refused every answer of `main` in its newest protocol mode, because `tools/list`
lacked three fields. Antigravity itself was not run.

## Cost

First index, seconds / peak memory / size on disk, before → after: cpp-httplib 0.6 s / 52 MB / 9 MB → 0.9 s / 106 MB / 15 MB, redis 2.8 s / 98 MB / 52 MB →
2.2 s / 106 MB / 54 MB, tokio 0.9 s / 47 MB / 18 MB → 0.7 s / 48 MB / 18 MB (single runs; differences under half a second are noise).

## Repeat it

Commits: [`commits.txt`](commits.txt), roles: [`repos.txt`](repos.txt). Scripts expect clones in `~/bench/repos/<owner_name>` and print their use at the top.
