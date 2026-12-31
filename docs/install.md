# Installing Codaris

One program without dependencies, for Windows (x64; on ARM64 it runs through Windows' own emulation), macOS (Apple Silicon and Intel) and Linux (x64 and ARM64).

## Install or update

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.ps1 | iex
```

Both fetch the latest release and check its SHA-256. The same command updates. Then `codaris doctor` says whether all is well.

Other ways:

- **From source**, Rust 1.89 or newer: `cargo install --locked --git https://github.com/brutalstein/codaris codaris`, or `cargo build --locked --release -p codaris` in a copy of the
  repository.
- **cargo binstall**: `cargo binstall --git https://github.com/brutalstein/codaris codaris`.
- **Homebrew and Scoop**: templates in [`packaging/homebrew`](../packaging/homebrew/codaris.rb) and [`packaging/scoop`](../packaging/scoop/codaris.json).
- **Shell completions**: `codaris completions <bash|zsh|fish|powershell>`.

## Connect a client

| Client | How |
|---|---|
| Claude Code | `claude plugin marketplace add brutalstein/codaris`, then `claude plugin install codaris@codaris-marketplace` |
| Codex, macOS and Linux | from a copy of this repository: `./plugin/scripts/install-codex.sh --binary "$(command -v codaris)"` |
| Codex, Windows | `.\plugin\scripts\install-codex.ps1 -Binary (Get-Command codaris.exe).Source` |
| Antigravity | the entry below in `~/.gemini/config/mcp_config.json` for all projects, or `<project>/.agents/mcp_config.json` for one; then refresh the MCP servers |
| Cursor | the entry below in `~/.cursor/mcp.json`, or `<project>/.cursor/mcp.json` |
| Any other MCP client | the entry below, or the command `codaris mcp` over standard input and output |

```json
{ "mcpServers": { "codaris": { "command": "codaris", "args": ["mcp"] } } }
```

If the client does not find `codaris`, write its whole path. From 0.5.0 on, `codaris mcp-config <cursor|antigravity|other>` prints the entry with the path in it.

**Which project is meant.** Codaris takes the folder it is started in. Some clients, Antigravity among them, start servers in the home folder; Codaris then uses
the workspace that the client reports, or the folder that the model names. That is new in 0.5.0; with 0.4.0, and wherever you want it settled for one project, use
`"args": ["mcp", "--project", "/path/to/project"]`.

## Check a download

| Platform | Program and plugin | Claude plugin alone |
|---|---|---|
| Windows x64 | `codaris-windows-x64.zip` | `codaris-claude-plugin-windows-x64.zip` |
| macOS, Apple Silicon | `codaris-macos-arm64.tar.gz` | `codaris-claude-plugin-macos-arm64.tar.gz` |
| macOS, Intel | `codaris-macos-x64.tar.gz` | `codaris-claude-plugin-macos-x64.tar.gz` |
| Linux x64 | `codaris-linux-x64.tar.gz` | `codaris-claude-plugin-linux-x64.tar.gz` |
| Linux ARM64 | `codaris-linux-arm64.tar.gz` | `codaris-claude-plugin-linux-arm64.tar.gz` |

```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
gh attestation verify codaris-linux-x64.tar.gz --repo brutalstein/codaris
```

Each release carries SHA-256 sums, a CycloneDX list of its parts and GitHub's proof of where it was built. Unless a release says otherwise, the programs are
**not** signed for Windows or notarized by Apple, so the system may warn at the first start.

## Optional: a small local model

Codaris needs no model. With `model.safetensors` and `tokenizer.json` (17.6 MB) of
[minishlab/blink-code-16M-int8](https://huggingface.co/minishlab/blink-code-16M-int8), revision `fab6ed20`, in a folder `codaris-model` beside the program,
plain-word questions are also ranked by meaning after the next `codaris index`. Sizes and BLAKE3 digests must match; Codaris never downloads it by itself.

## Remove

`codaris forget` deletes the index of a project. Indexes live outside your projects: `%LOCALAPPDATA%\Codaris` on Windows, `~/Library/Application Support/Codaris`
on macOS, `~/.local/share/Codaris` on Linux (or `Codaris` in `XDG_CACHE_HOME`, where that is set). Delete that folder and the program, and nothing is left.
