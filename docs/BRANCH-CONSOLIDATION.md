# Branch consolidation (2026-12-29)

The verified development base is `262eec261765b35dfedd057119795d0ecf56661b` (PR #51). Its eight platform/supply-chain checks and three evidence jobs passed on the exact source revision: [CI](https://github.com/brutalstein/codaris/actions/runs/52419714081), [evidence](https://github.com/brutalstein/codaris/actions/runs/52419713934). Main was advanced to this exact commit without rewriting history or publishing a release. This does not imply production readiness; the independent accuracy campaign remains open, and the Windows unchanged-scan trade-off is documented in EVIDENCE-GATE.md.

## Consolidation decisions

| Branch or group | Decision |
|---|---|
| claude/architecture-intelligence, claude/function-localization, claude/function-localization-2, claude/loving-galileo-8eff60, claude/multi-hop-investigation, claude/peaceful-torvalds-593316, claude/semantic-relations | Already ancestors of the verified base; no duplicate merge. |
| feat/context-evidence, feat/fresh-holdout-v2, feat/issue-reports, feat/production-v0.3.0, main-e0ymoj | Already ancestors; their subsequent improvements are preserved. |
| fix/evidence-driven-release | Verified base; includes Rust/Go context, explicit investigation, freshness, and evidence workflow. |
| claude/vigilant-heisenberg-s0st60 at 074a3dcd85843dd0c70341d8c25b27b5be209d8a | Integrate later Rust resolver changes and tests, commit-retrieval harness, and historical raw results. The prior trace result remains untouched under its original path. |
| fix/portable-plugin-runtime at f046c924e9d4cadd85a8b986f2b098cc5ec2729e (PR #43) | Port direct DLL import validation, deterministic parser tests, and the isolated Codex fixture into the current implementation. Retain the modern restricted-PATH launch and 15-tool contract. Do not overwrite current docs, old reports, or dependency versions. |
| feat/section3-adaptive-context at b206c173ed86cd45fb1a7b8fd3e7b8ccb05e42e8 (PR #27) | Preserve as a historical experimental branch. It is 233 commits behind the verified base and changes the pre-rename context engine. Current path-aware routing, budget-scaled retrieval and explicit negative evidence supersede much of it. Broad dependency-word routing and ranking changes are not reintroduced without fresh measurements. |
| dependabot/cargo/blake3-1.8.9 (PR #47) | Not merged: its last CI failed. |
| dependabot/cargo/notify-8.2.1, dependabot/cargo/regex-1.13.2, dependabot/cargo/tree-sitter-c-sharp-0.24.0 | Not merged: these pre-rename lockfile updates are divergent and must be regenerated and tested individually on the current dependency graph. |

No branch or historical evidence was deleted. Original branches remain accessible for review.

## New combined candidate

The new candidate retains both prior Rust/Go measurements separately and adds the later resolver code, the older portability preflight, and a strengthened restored-mtime regression. Neither the prior green CI nor older competitor results prove this combined source revision. Require the complete cross-platform CI, evidence gate, and a reproducible independent benchmark before advertising new accuracy or release readiness. The older PE check complements rather than replaces the actual launcher test. No live agents or paid API calls were run during consolidation.
