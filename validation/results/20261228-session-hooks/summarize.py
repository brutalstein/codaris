"""Summarize result files of `validation/harness/hook_ab.py`: python summarize.py FILE [FILE ...]

Each arm is compared with `none` on the same tasks and models; the interval is a
paired bootstrap over (task, model) pairs, 95%. Several files are pooled.
"""
import collections
import json
import random
import statistics
import sys

rows = [json.loads(line) for name in sys.argv[1:] for line in open(name, encoding="utf-8")]
arms = sorted({r["arm"] for r in rows}, key=lambda arm: (arm != "none", arm))
random.seed(0)


def show(selected, title):
    print("##", title)
    for arm in arms:
        these = [r for r in selected if r["arm"] == arm]
        line = f"  {arm:12} sessions={len(these)}"
        line += f" right={sum(r['right'] for r in these)}/{sum(r['questions'] for r in these)}"
        for key in ("tool_calls", "tokens", "cost_usd", "seconds"):
            if all(key in r for r in these):
                line += f" {key}={statistics.mean(r[key] for r in these):.4g}"
        print(line)
    for arm in arms[1:]:
        out = []
        for key in ("tool_calls", "tokens", "cost_usd"):
            if not all(key in r for r in selected):
                continue
            pairs = collections.defaultdict(lambda: ([], []))
            for r in selected:
                if r["arm"] in ("none", arm):
                    pairs[(r["task"], r["model"])][r["arm"] != "none"].append(r[key])
            values = [(statistics.mean(a), statistics.mean(b)) for a, b in pairs.values() if a and b]

            def change(sample):
                return (sum(b for _, b in sample) / sum(a for a, _ in sample) - 1) * 100

            resampled = sorted(change(random.choices(values, k=len(values))) for _ in range(4000))
            out.append(f"{key} {change(values):+.1f}% [{resampled[100]:+.1f}, {resampled[3899]:+.1f}]")
        print("   ", arm, "vs none:", "; ".join(out))


show(rows, "all models")
for model in sorted({r["model"] for r in rows}):
    show([r for r in rows if r["model"] == model], model)
