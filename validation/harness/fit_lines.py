#!/usr/bin/env python3
"""Weights that decide which lines an answer shows where the functions of a file got a closer look (`LED_WEIGHTS` in `ranker/region_weights.rs`).

    python validation/harness/fit_lines.py --data DIR [--write]

DIR is that of `mine_issues.py`. A segment counts as wanted as far as it lies in a function that the fix changed. That is a narrower wish than what
`fit_regions.py` learns from, the lines a developer should read: such weights alone fill large budgets worse. The program uses the mean of both, which
showed more of the changed lines than either at 1,000, 2,000, 4,000 and 8,000 tokens (docs/engineering/TRIALS.md, trials 23 to 27).
"""

import argparse
import gzip
import json
import re
import sys
from pathlib import Path

import numpy as np

from fit_files import RUST
from fit_regions import fit

PLACE = RUST / "region_weights.rs"


def held(name: str, text: str) -> tuple[np.ndarray, float]:
    weights = re.search(rf"{name}_WEIGHTS: RegionSignals = \[(.*?)\]", text)[1]
    return np.array([float(v) for v in weights.split(",")]), float(re.search(rf"{name}_BIAS: f32 = (-?[\d.]+)", text)[1])


def segments(folder: Path) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    signals, wanted, weight = [], [], []
    for file in sorted(folder.glob("t/*.json.gz")):
        issue = json.load(gzip.open(file, "rt"))
        for path, _, parts in issue.get("segments", []):
            if not (touched := issue["lines"].get(path)):
                continue
            good = set(touched)
            for of, first, last in issue["changed"]:
                if of == path:
                    good.update(range(first, last + 1))
            total = sum(last - first + 1 for first, last, _ in parts)
            for first, last, row in parts:
                signals.append(row)
                wanted.append(sum(line in good for line in range(first, last + 1)) / (last - first + 1))
                weight.append((last - first + 1) / total)
    return np.array(signals), np.array(wanted), np.array(weight)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    text = PLACE.read_text(encoding="utf-8")
    (read, read_bias), (changed, changed_bias) = held("REGION", text), fit(*segments(args.data))
    weights, bias = (read + changed) / 2, (read_bias + changed_bias) / 2
    new = f"const LED_WEIGHTS: RegionSignals = [{', '.join(f'{v:.3f}' for v in weights)}];\nconst LED_BIAS: f32 = {bias:.3f};\n"
    print(new)
    if args.write:
        PLACE.write_text(re.sub(r"const LED_WEIGHTS.*?LED_BIAS.*?\n", new, text, flags=re.S), encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
