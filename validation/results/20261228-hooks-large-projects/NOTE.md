# Session hooks: large projects and ordinary prompts, 2026-12-28

Follow-up to [the first comparison](../20261228-session-hooks/NOTE.md), same harness, models
and settings. `v1` is the version measured there, `v2` the one described here.

## What was wrong

1. In a large project the 4,000-byte map went to the most imported files, which are shared
   helpers. Django's map showed neither `http`, `urls` nor `forms`.
2. A plain word of 8 or more letters that is also exactly one definition counted as a name,
   so "add validation" pulled about 4 KB of unrelated code into the conversation.

## What changed

1. With more than 150 source files, most of them without a line, the most imported files
   get half of the map and the other half names the folders and the files in them.
2. A plain word counts as a name only where the prompt uses it as one: capitalised inside a
   sentence, `name(`, "calls name", "name class", or the Turkish forms.

## Prompts (offline, `validation/harness/hook_prompts.py`, 5 projects)

| | v1 | now |
|---|---|---|
| 30 ordinary prompts, used while writing the rule: context added | 25/150 | 0/150 |
| their 12 naming prompts: definition shown | 8/12 | 12/12 |
| 20 ordinary prompts written after the rule: context added | 8/100 | 2/100, then 1/100 |
| their 9 naming prompts: definition shown | 5/9 | 9/9 |

"2/100, then 1/100": one of the two misses led to a last correction of the rule ("the call
fails"), so only the first number is a fresh one.

## Conversations (live)

`hook_ab_large.json`: 16 questions written before the change, on django `bb4be85`, cargo
`547f5f3` and scikit-learn `d7914e8`; 27 conversations per arm. Django's map was looked at
while building; those of cargo and scikit-learn were not.

| 1,812 to 7,109 tracked files | Right answers | Tool calls | Cost |
|---|---|---|---|
| none | 141/144 | 6.6 | $0.057 |
| v1 | 144/144 | 5.9 | $0.067 |
| v2 | 142/144 | 4.1 | $0.048 |
| v2 against v1 | | -30% [-61, -4] | -29% [-48, -17] |
| v2 against none | | -37% [-67, -15] | -16% [-30, +18] |

Smaller projects, 9 conversations per arm, v2 with the folder list at any size:

- hono (199 source files): no difference in tool calls to v1 (-2% [-24, +16]). Both versions
  made no fewer calls than no hooks and cost more (v2 +48% [+15, +65]).
- ripgrep (68 source files): worse than v1, tool calls +65% [+35, +167]. The list is
  therefore off below 150 files; for ripgrep, requests, click and gin the shipped map is byte
  for byte that of v1.

`python ../20261228-session-hooks/summarize.py FILE ...` gives the rows against `none`.

## Limits

- The cut at 150 lies between two measured projects, 68 and 199 files; it is not tuned.
- Per project only 9 conversations per arm; the intervals over projects are wide and the
  saving in cost against no hooks is not certain. Cargo showed the least gain (7.4 calls,
  v1 6.8, none 8.6).
- Tasks and prompts were written by the author of the feature. Linux, no MCP server.
- The first index of VS Code (21,772 files) took 59 s, close to the 60 s limit of the
  session hook; later starts took about 3 s.
