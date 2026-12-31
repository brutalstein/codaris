# Referees for calls

Each writes, for a checked-out repository, which definition every call reaches: `{"files": […], "sites": [[file, line, name, [file, line, name] | "library", …]]}`.
`score.py` lays the answers of Codaris beside it; `file_links.py` asks how many of the files that a file calls into the project map holds.

| Language | Referee | Run |
|---|---|---|
| Kotlin | the Kotlin 2.0.21 compiler (K1 frontend), without the project's libraries | `kotlin/run.sh <repo> <out.json>` |
| PHP | PHPStan 2 at level 0, without the project's libraries | `cd php && composer install`, then `php/run.sh <repo> <out.json>` |
| Ruby | Ruby itself: `TracePoint` while the project's own tests run | `ruby/run.sh <repo> <out.json> "<test files>" "<ruby flags>"` |
| Rust | rust-analyzer, on a copy whose manifests name no crate from outside | `rust_calls.py <repo> <out.json>` |
| Go | gopls, without the project's modules | `go_calls.py <repo> <out.json> [gopls]` |

`rivals.py read` indexes a copy of a project with Codaris, Repowise and codegraph and reads their graphs; `rivals.py score` lays all of them beside a referee.

Ruby has no compiler that knows what a call reaches, so only lines that the tests run are judged, and what runs is a method that may stand in for the
one that is named; `score.py` counts that as right where Codaris knows the one replaces the other, and says how often (`run-time`).
Calls that Ruby makes by itself (`to_s` in a string, `<=>` in `sort`) are left out.

Kotlin calls with a parameter whose type is in a missing library are skipped: the compiler cannot settle them either.
