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

| Java | javac's own attribution, without the project's libraries | `java JavaCalls.java <repo> <out.json>` |
| C# | Roslyn, without the project's packages | `cd csharp && dotnet run -- <repo> <out.json>` |
| C, C++ | clang through libclang, with the project's own build flags | `clang_calls.py <repo> <out.json> <compile_commands.json>` |
| TypeScript, JavaScript, Python | the TypeScript compiler and pyright, from `../relations_oracle.mjs` and `.py` | `from_relations.py`, which puts their answers in the shape above |

## Codaris beside other tools

`rivals.py read <repo> <out> --codaris <example> --repowise <exe> --codegraph <exe>` indexes a copy of a project with each tool and reads its graph: for each,
`[file, first line, last line, name]` of the caller and the same of what it calls. For Codaris `<example>` is `target/release/examples/systems`, or `links` for
TypeScript, JavaScript and Python.

`rivals.py score <repo> <referee.json> <out>` lays all of them beside a referee. An edge is right only when it names the one definition that the
compiler names. The same name in the same folder with other parameters is an `overload` and counts as wrong; `lenient_precision` says what it
would be if it counted as right. Where a tool names several candidates for one call, each is an edge, so all but one are wrong. Which definition a line
belongs to comes from `outline.py`, a plain Tree-sitter parse that shares no code with any of the tools. An accessor of C#
(`get`, `set`) goes by the name of its property, and a class within a function of Kotlin is a class of its own. Left out for all tools alike: calls
that the compiler makes and nobody wrote, callers that are no function, and places where the referee itself does not know.

`rescore.py` counts the same again with other code and with Universal Ctags for the definitions. The two agree within two points in most languages.
Ctags knows fewer definitions in TypeScript, JavaScript and Ruby, so its numbers are lower there, in the same order.
`../test_call_scoring.py` checks both on small cases whose answer is known.

Ruby has no compiler that knows what a call reaches, so only lines that the tests run are judged, and what runs is a method that may stand in for the
one that is named; `score.py` counts that as right where Codaris knows the one replaces the other, and says how often (`run-time`).
Calls that Ruby makes by itself (`to_s` in a string, `<=>` in `sort`) are left out.

Kotlin calls with a parameter whose type is in a missing library are skipped: the compiler cannot settle them either.
