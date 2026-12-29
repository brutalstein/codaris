# Security Policy

Codaris (version 0.5.0) is local-first developer tooling. **Do not assume that the 0.5.x release has undergone an independent third-party security audit.**

## Reporting Vulnerabilities

Please do **not** disclose proof-of-concept secrets or sensitive repository content in public issues. Contact the repository owner privately via GitHub security advisories or profile contact information.

## Supported Platforms & Versions

Only the latest release receives security fixes (currently `0.5.x`). Release archives for **Windows (x64)**, **macOS (arm64 & x64)**, and **Linux (x64 & arm64)** are built by CI from a version tag after all test, lint, and supply-chain gates pass. Always verify downloads before execution:

```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
gh attestation verify codaris-windows-x64.zip --repo brutalstein/codaris
gh attestation verify codaris-macos-arm64.tar.gz --repo brutalstein/codaris
gh attestation verify codaris-linux-x64.tar.gz --repo brutalstein/codaris
```

`BUILD-INFO.txt` inside each archive records the platform, Rust target triple, Git commit, compiler versions, and code-signing status. Dependencies are constrained by `deny.toml` (permissive licenses, crates.io only, checked across all 6 platform target triples) and audited against RustSec in CI (`cargo audit --deny warnings`).

## Local-First Security Boundaries

- **Zero background network listeners or telemetry**: Indexing and search run strictly locally. No HTTP server is opened.
- **User-private index storage**: Per-user index directories are created outside source trees (`%LOCALAPPDATA%\Codaris` on Windows with inherited user ACLs; `~/Library/Application Support/Codaris` on macOS and `~/.local/share/Codaris` on Linux with `0700` directory permissions and `0600` SQLite file permissions).
- **Minimal, audited `unsafe` boundary**: `#![forbid(unsafe_code)]` is enforced on 7 of 8 crates (`codaris-cli`, `codaris-mcp`, `codaris-watch`, `codaris-relations`, `codaris-semantics`, `codaris-syntax`, `codaris-index`), with `unsafe_code = "deny"` workspace-wide and `#![deny(clippy::unwrap_used)]` / `#![deny(clippy::expect_used)]`. The sole audited `unsafe` code is the narrow Windows-only `kernel32.dll` metadata boundary in `crates/codaris-core/src/win_meta.rs` (`GetFileInformationByHandleEx`, `GetFileInformationByHandle`, `GetVolumeInformationByHandleW`, `GetVolumePathNameW`, `GetDriveTypeW`) required to query NTFS/ReFS `ChangeTime`, `FileId`, and local volume capabilities on stable Rust 1.89.
- **Hooks are opt-in**: The plugin registers no hooks. Once explicitly registered by the user, hooks index the Git repository Claude Code opens in and pass bounded maps/excerpts to Claude.
- **Explicit network boundary (`codaris look`)**: `codaris look <owner/name>` is the only command that accesses the network, and only when explicitly invoked. It runs the user's installed `git` over HTTPS against `github.com` (other protocols, hooks, fsmonitor, credential prompts, submodules, and LFS smudge are disabled). Nothing in the cloned copy is built or executed.
- **Read-only MCP access to saved repos**: MCP tool calls can query a repository saved via `codaris look` through `repo`, but can never fetch, update, or delete one.
- **Official AI clients untouched**: Claude Code and Codex remain the original native executables; Codaris never collects credentials, proxies API requests, or alters client authentication.
- **External AI transmission notice**: Excerpts returned by MCP tools or hooks are sent to the user's configured AI provider under the client's existing settings and enterprise policies. Local indexing does not prevent the AI client from transmitting returned snippets.
- **Pinned optional local model**: The optional embedding table (`codaris-model/`) is loaded only if file sizes and BLAKE3 digests match the pinned release. Codaris never downloads models automatically.
- **Sensitive filenames & excerpt redaction**: Codaris skips common credential/key filenames (`.env*`, `id_rsa`, `id_ed25519`, `id_ecdsa`, `id_dsa`, `*.pem`, `*.key`, `*.pfx`, `*.p12`, `*.ppk`, `*.tfstate`, etc.), sensitive directories (`.ssh`, `.aws`, `.kube`, `.docker`, `.gnupg`, etc.), and masks common secret shapes (including multiline private key bodies) before returning excerpts. **This is defense-in-depth, not a complete secret scanner.**
- **Cloud-only placeholder safety**: OneDrive/Cloud Files placeholders on Windows (`OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS`) and APFS `SF_DATALESS` / `.icloud` placeholders on macOS are skipped without reading or downloading them.
- **Untrusted source data**: All text read from indexed repositories is marked and treated as untrusted data, never instructions.

## Known Limitations

- Standalone CLI queries reconcile the workspace before answering; the long-lived MCP server uses native OS filesystem notifications (`ReadDirectoryChangesW` on Windows, `FSEvents` on macOS, excluded-dir-aware `inotify` on Linux).
- Filesystem permission errors may produce partial indexes (unreadable folders are skipped and counted, and previously cached text from revoked paths is removed).
- SQLite index databases contain source text and should be protected as sensitive local data. Freed pages are zeroed (`PRAGMA secure_delete = ON`), and the full-text segments are merged when files are removed or excluded, or when enough edits have gathered, though WAL frames written prior to deletion can persist until the final connection closes.
- An index written by a newer Codaris schema version is refused rather than mutated.
- Release binaries are not Authenticode-signed or Apple-notarized unless signing secrets are configured in CI; verify SHA-256 checksums, CycloneDX SBOMs, and GitHub build-provenance attestations.
- Validation never spawns a live Claude/Codex session unless `--enable-live-model-tests` and an explicit approval token are provided and subscription checks pass (see `validation/README.md`).
