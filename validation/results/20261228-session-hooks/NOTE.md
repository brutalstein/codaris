# Claude Code session hooks: live comparison, 2026-12-28

Question: does giving Claude Code a code map at session start, and the named code with
each prompt, reduce the tool calls it makes, without losing correct answers?

Short answer: fewer tool calls, the same answers, **no saving in money** (more expensive
for a single question), about the same time.

## Setup

- Harness: `validation/harness/hook_ab.py`, Claude Code 2.1.358, models haiku, sonnet,
  opus (command-line aliases), Linux, tools `Read,Grep,Glob,Edit`, no user settings, no
  MCP servers, no slash commands. Arm `none` differs only by the missing hooks.
- Projects, pinned: requests `411597a`, ripgrep `496a9db`, hono `e5918fd` (used while
  building the map); click `fb0a8e1`, gin `83c3daf` (held out, see limits).
- Tasks: `hook_ab_tasks.json` (15 find or relation questions, 4 code fixes graded by the
  project's tests) and `hook_ab_heldout.json` (10 questions). A "talk" asks one
  project's questions in one conversation; a "single" session asks one.
- Intervals: 95%, paired bootstrap over (task, model). `python summarize.py FILE ...`.

## Result of the shipped configuration (4,000-byte map, both hooks)

Run 3, after the map was frozen; change against `none`:

| Sessions | Right answers (none / hooks) | Tool calls | Cost |
|---|---|---|---|
| held-out talks (24 + 24) | 120/120, 120/120 | -21% [-30, -12] | +50% [+30, +66] |
| earlier talks (18 + 18) | 84/84, 84/84 | -31% [-48, -15] | +6% [-29, +38] |
| all single questions (74 + 74) | 73/74, 74/74 | -20% [-31, -8] | +55% [+36, +78] |

Run 4 repeated the talks on all five projects (45 sessions per arm, `none` as base):

| Arm | Right answers | Tool calls | Cost |
|---|---|---|---|
| both hooks, 4,000-byte map | 216/216 | -32% [-45, -18] | +9% [-8, +35] |
| both hooks, 2,000-byte map, smaller excerpts | 216/216 | -16% [-24, -5] | +12% [-1, +30] |
| prompt hook only | 215/216 | -8% [-18, +3] | +7% [-2, +18] |
| none | 215/216 | 7.6 per talk | |

Code fixes passed in every arm of every run (136 of 136), so they show no difference.

Cost is the list-price figure Claude Code reports. It rises because the injected text is
written to the prompt cache at the start and read on every later request; fewer requests
make up for it only partly. Wall-clock time changed by about a second or less.

## Choices the measurements decided

- Run 1 (`run1-*`, 324 single sessions): a third hook that added an outline and importers
  after each file read brought no further drop in tool calls and cost more. Removed.
- Run 2 (`run2-*`): map sizes 2,000, 4,000 and 8,000 bytes. 8,000 cost more than 4,000
  with no fewer calls; 4,000 was taken. Cost and token fields were removed from
  `run2-map-size-talk.jsonl`: the harness summed Claude Code's running totals once per
  turn. The harness now keeps the last total; run 3 talk rows were recomputed from the
  raw streams, run 4 used the fixed harness.
- Run 4 (`run4-*`): a leaner variant did worse on tool calls and no better on cost.

## Limits

- The tasks were written by the author of the feature, and answers are graded by the
  presence of the expected file and symbol names.
- "Held out" is weaker than it sounds: the click and gin maps were looked at once before
  run 3, which showed that Go methods were missing; that general defect was fixed first.
- Small and medium projects (130 to 561 tracked files). On a large one the map can list
  only a small part.
- Measured on Linux without the Codaris MCP server or a project instruction file, so it
  says nothing about the hooks on top of those. Windows CI runs the hook tests only.
- Few repetitions for the larger models; most per-model intervals are wide.
