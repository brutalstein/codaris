<h1 align="center">Codaris</h1>

<p align="center">
  <b>Local code search and call graphs for AI coding agents.</b><br>
  Ask about a bug or a function. Get the file, the lines and the callers, inside a token budget.
</p>

<p align="center">
  <a href="https://github.com/brutalstein/codaris/actions/workflows/ci.yml"><img src="https://github.com/brutalstein/codaris/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/brutalstein/codaris/releases/latest"><img src="https://img.shields.io/github/v/release/brutalstein/codaris?label=release&color=2563eb" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2563eb" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#connect-your-agent">Connect</a> ·
  <a href="#what-you-can-ask">Use</a> ·
  <a href="#measured">Measured</a> ·
  <a href="#limits">Limits</a> ·
  <a href="#documentation">Docs</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/demo-dark.svg">
  <img src="docs/assets/demo-light.svg" width="100%" alt="A bug report in plain words leads to two functions of sessions.py in psf/requests; the callers of should_strip_auth are listed with file and line.">
</picture>

An agent that greps and reads whole files spends most of its tokens on code it does not need. Codaris keeps a private index on your machine and answers with
places: ranked files, the functions a report is about, who calls what. It is one Rust program, a command line and an MCP server.

- **Nothing is uploaded.** No account, no telemetry, no model call. Your agent sees only the excerpts it asks for.
- **Never out of date.** Every line is checked against the file before it is shown, also right after an edit or a branch switch.
- **Says what it does not know.** A call is `inferred`, `possible` or `unresolved`, and an answer that was cut says so.

## Install

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.ps1 | iex
```

Then, in any project:

```sh
codaris context "login fails when the token has expired"
```

This page describes 0.5.0. `codaris --version` says which one you have, and the install command also updates. An index from 0.4.0 is rebuilt by itself.

[All platforms, checksums and other ways to install](docs/install.md)

## Connect your agent

**Claude Code**

```sh
claude plugin marketplace add brutalstein/codaris
claude plugin install codaris@codaris-marketplace
```

**Cursor, Antigravity and other MCP clients**: add this to the client's MCP settings.

```json
{ "mcpServers": { "codaris": { "command": "codaris", "args": ["mcp"] } } }
```

Codaris finds the project that the client has open, also in clients that start servers in your home folder, as Antigravity does. `codaris mcp-config antigravity` prints the entry with the whole path in it.

**Codex** has [a script](docs/install.md#connect-a-client). The same page says where each client keeps its settings.

## What you can ask

| Question | Command | MCP tool |
|---|---|---|
| Where is this bug, or how does this work? | `codaris context "<words or a whole report>"` | `codaris_context` |
| Which functions does a report point to? | `codaris locate <file>` | `codaris_context` |
| Who calls this, and what does it reach? | `codaris trace callers <name>` | `codaris_trace` |
| How does A lead to B? | `codaris investigate --from <a> --to <b>` | `codaris_investigate` |
| What is this project made of? | `codaris architecture` | `codaris_architecture` |
| The same about a project on GitHub | `codaris look <owner>/<name>` | `repo` on most tools |

Call graphs: TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP, Ruby. Any other text is searched by its words.
[What works in which language](docs/reference.md#language-support-by-capability)

## Measured

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/issues-dark.svg">
  <img src="docs/assets/issues-light.svg" width="100%" alt="1,148 real bug reports: Codaris names a right file first in 64 percent, Semble in 38 percent; within 1,000 tokens Codaris shows a changed line in 43 percent, Semble in 18 percent.">
</picture>

**Bug reports.** 1,148 reports from SWE-bench Multilingual, SWE-bench Lite and Loc-Bench, 210 projects. The order of files was frozen before these sets were opened.
Codaris is ahead of [Semble](https://github.com/MinishLab/semble) on every measure and with every budget.

**Who calls whom.** 36 open projects, three per language, named in advance and never looked at before: about 103,000 links from a function to one that it calls. The
language's own compiler or analyser says what is right, for Ruby its running tests. F1, the mean over projects:

| | Go | Python | PHP | Java | C# | TS | C++ | JS | Rust | C | Kotlin | Ruby |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **Codaris** | **100.0** | **99.5** | **99.5** | 98.9 | **97.7** | **96.7** | **95.6** | **95.4** | 93.5 | 93.0 | **90.4** | **80.3** |
| Repowise | 87.1 | 98.2 | 98.7 | **99.9** | 93.1 | 68.8 | 82.5 | 64.1 | **94.6** | 97.7 | 86.5 | 42.0 |
| codegraph | 99.3 | 91.9 | 84.3 | 90.9 | 63.5 | 89.6 | 85.3 | 75.9 | 86.8 | **98.4** | 80.7 | 71.7 |

Codaris is ahead in nine of twelve languages, and **behind in C, Rust and Java**. In the 220 projects that it was improved on since, it is behind in Java only;
that shows less, so those scores [stand apart](docs/BENCHMARKS.md#who-calls-whom).

**Waiting.** The first answer in a new project, index included, takes 0.14 s in Flask, 2 s in Redis and 19 s in Kubernetes with its 32,000 files; later answers take
27, 203 and 318 ms. Semble needs 2 to 18 times as long for the first one and 4 to 14 times the memory, but **its later answers are faster** in small and middle projects (6 and 112 ms).

[Every table, what was tuned on what, and where Codaris is behind](docs/BENCHMARKS.md)

## Limits

- In more than a third of real bug reports the first file is not the right one. In nine of ten it is among the first ten, so read on before you edit.
- Calls are bound by reading the source, not by building it. Reflection, code made by a build step and Ruby that writes Ruby are not followed.
- There is no model of word meanings. A question that shares no word with the code is a guess; use the project's own words, or paste the report.
- JavaScript, TypeScript and Go reports start at the right file in fewer than half of the cases.
- An index holds excerpts of your code, unencrypted, in your user folder. `codaris forget` removes it.

## How it works

1. `codaris index` reads the project with [Tree-sitter](https://tree-sitter.github.io/) into SQLite, outside your project. It honours `.gitignore` and leaves out secrets, builds and dependencies.
2. A question is matched against words, names, paths and traces of the report. Small models of decisions, learned from fixed bugs and compiled into the program, order files and then functions.
3. Calls are bound from imports, types and declarations when a question needs them. No compiler or language server runs.
4. Before an answer goes out, each file is compared with its hash. What changed is read again.

[Architecture](docs/architecture.md) · [Security and privacy](SECURITY.md)

## Documentation

| | |
|---|---|
| [Installation](docs/install.md) | platforms, clients, checksums, removal |
| [Reference](docs/reference.md) | commands, languages, output, recovery |
| [Benchmarks](docs/BENCHMARKS.md) | rivals, methods, every table |
| [Evidence](docs/EVIDENCE.md) | what is proven, what is not, and the raw runs |
| [Trials](docs/engineering/TRIALS.md) | ideas tried on ranking, also those that failed |
| [Changelog](CHANGELOG.md) | what changed |

## Contributing

A wrong answer on a public repository is the most useful report there is: [tell us](https://github.com/brutalstein/codaris/issues/new/choose).
[CONTRIBUTING.md](CONTRIBUTING.md) explains the checks; changes to ranking come with scores before and after.

[MIT](LICENSE). Not affiliated with Anthropic, OpenAI, Google, Cursor or any project it is compared with.
