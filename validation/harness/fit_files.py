#!/usr/bin/env python3
"""Fits the order of files for reports: small trees over the signals of a file and what its functions say (`ranker/files.rs`).

    python validation/harness/mine_issues.py plan --out DIR && python validation/harness/mine_issues.py run --out DIR
    python validation/harness/fit_files.py --data DIR/x [--write]

Without `--write` it only cross-validates, by repository. The signals of the functions are worked out here from what was mined, as `signals` in
`ranker/files.rs` does.
"""

import argparse
import collections
import hashlib
import re
import sys
from pathlib import Path

import numpy as np

from fit_functions import RUST, flat

SAID = 10
FAR, NOWHERE = -20.0, 10.0
KNOBS = dict(objective="lambdarank", n_estimators=150, num_leaves=12, learning_rate=0.06, min_child_samples=80, subsample=0.8, subsample_freq=1,
             colsample_bytree=0.4, reg_lambda=5, max_bin=127, verbose=-1, random_state=1, lambdarank_truncation_level=20, deterministic=True, force_col_wise=True)


def table(name: str, text: str) -> np.ndarray:
    return np.array([float(v) for v in re.findall(r"^    (-?[\d.]+)(?:e-?\d+)?, // ", re.search(rf"// {name}\n(.*?)// end", text, re.S)[1], re.M)])


def grown(rust: str, signals: np.ndarray) -> np.ndarray:
    """What the trees of `function_weights.rs` say of each row."""
    roots = [int(v) for v in re.search(r"ROOTS: &\[u16\] = &\[(.*?)\];", rust, re.S)[1].split(",")]
    nodes = re.findall(r"\((\d+), (-?[\d.]+), (-?\d+), (-?\d+)\)", re.search(r"NODES.*?= &\[(.*?)\];", rust, re.S)[1])
    signal, limit = np.array([int(n[0]) for n in nodes]), np.array([float(n[1]) for n in nodes], np.float32)
    low, high = np.array([int(n[2]) for n in nodes]), np.array([int(n[3]) for n in nodes])
    leaves = np.array([float(v) for v in re.search(r"LEAVES: &\[f32\] = &\[(.*?)\];", rust, re.S)[1].split(",")])
    total = np.zeros(len(signals))
    for root in roots:
        at = np.full(len(signals), root)
        while (live := np.flatnonzero(at >= 0)).size:
            here = at[live]
            at[live] = np.where(signals[live, signal[here]] <= limit[here], low[here], high[here])
        total += leaves[~at]
    return total


class Now:
    """The weights that the program holds."""

    def __init__(self) -> None:
        self.functions = (RUST / "function_weights.rs").read_text(encoding="utf-8")
        self.alone = table("ALONE", self.functions)
        weights = (RUST.parent / "ranker_weights.rs").read_text(encoding="utf-8")
        self.files = np.array([float(v) for v in re.findall(r"-?\d+\.\d+", re.search(r"report: \[(.*?)\]", weights, re.S)[1])])


def features(row: dict, now: Now) -> np.ndarray:
    count = len(row["fp"])
    said = np.zeros((count, SAID), np.float32)
    said[:, :4], said[:, 5] = FAR, NOWHERE
    place = {path: at for at, path in enumerate(row["fp"])}
    if len(row["X"]):
        alone = row["X"] @ now.alone
        order = np.argsort(-alone, kind="stable")
        closer = np.full(len(alone), FAR)
        if len(row["led"]):
            score = grown(now.functions, np.c_[row["X"][row["led"]], row["Z"]].astype(np.float32))
            closer[row["led"]] = score - score.max()
            led = set(row["led"].tolist())
            order = np.concatenate([row["led"][np.argsort(-score, kind="stable")], [i for i in order if i not in led]]).astype(int)
        alone = alone - alone.max()
        chances = np.exp(alone) / np.exp(alone).sum()
        for rank, function in enumerate(order):
            at = place.get(row["path"][function])
            if at is None:
                continue
            if said[at, 4] == 0:
                said[at, 0], said[at, 1], said[at, 5] = alone[function], closer[function], np.log1p(rank)
            elif said[at, 4] == 1:
                said[at, 2], said[at, 3] = alone[function], closer[function]
            said[at, 4] += 1
            said[at, 6] += chances[function]
            said[at, 7:10] += [rank < 10, rank < 30, rank < 100]
        said[:, 4] = np.log1p(said[:, 4])
    score = row["F"] @ now.files
    spot = np.empty(count)
    spot[np.argsort(-score, kind="stable")] = np.arange(count)
    return np.c_[row["F"], said, score - score.max(), np.log1p(spot)].astype(np.float32)


def load(folder: Path) -> list[dict]:
    rows = []
    for file in sorted(folder.glob("*.npz")):
        with np.load(file) as held:
            row = {name: held[name] for name in ("F", "fy", "fp", "X", "led", "Z", "path", "gold")}
            row |= {name: str(held[name]) for name in ("lang", "repo")}
        if len(row["F"]):
            rows.append(row)
    return rows


def fit(rows: list[dict]):
    import lightgbm

    rows = [row for row in rows if row["fy"].any()]
    ranker = lightgbm.LGBMRanker(**KNOBS)
    return ranker.fit(np.concatenate([r["H"] for r in rows]), np.concatenate([r["fy"] for r in rows]), group=[len(r["fy"]) for r in rows])


def grade(rows: list[dict], scores: list) -> np.ndarray:
    out = []
    for row, score in zip(rows, scores):
        hit = row["fy"][np.argsort(-score, kind="stable")]
        first = 1 / (1 + np.flatnonzero(hit)[0]) if hit.any() else 0
        out.append([hit[:1].any(), hit[:5].any(), hit[:10].any(), hit[:10].sum() / len(row["gold"]), first])
    return np.array(out, float)


def scale(rows: list[dict], scores: list) -> float:
    """How far apart scores have to be for `regions::file_chance` to say how often a file is the one."""
    text = (RUST / "region_weights.rs").read_text(encoding="utf-8")
    by_place, by_share = (float(v) for v in re.search(r"FILE_WEIGHTS.*?\[(.*?)\]", text)[1].split(",")[:2])
    bias = float(re.search(r"FILE_BIAS: f32 = (-?[\d.]+)", text)[1])

    def loss(times: float) -> float:
        total = 0.0
        for row, score in zip(rows, scores):
            order = np.argsort(-score, kind="stable")[:10]
            all_ = np.sort(score)[::-1][:12]
            share = np.exp(times * (score[order] - all_[0])) / np.exp(times * (all_ - all_[0])).sum()
            chance = 1 / (1 + np.exp(-(by_place * np.log1p(np.arange(len(order))) + by_share * share + bias)))
            total -= np.log(np.where(row["fy"][order] > 0, chance, 1 - chance) + 1e-9).sum()
        return total

    return min((loss(times), times) for times in np.arange(0.2, 4.01, 0.1))[1]


def write(model, times: float) -> None:
    def number(value: float) -> str:
        return np.format_float_positional(np.float32(value), unique=True, trim="0")

    roots, nodes, leaves = flat(model)
    (RUST / "file_weights.rs").write_text(
        "// Written by validation/harness/fit_files.py; do not edit by hand.\n#![allow(clippy::excessive_precision, clippy::approx_constant)]\n#![cfg_attr(rustfmt, rustfmt_skip)]\n\n"
        f"/// Makes the scores of files far enough apart for the chances of `regions.rs`.\npub(super) const SCALE: f32 = {number(times)};\n"
        f"pub(super) const ROOTS: &[u16] = &[{', '.join(map(str, roots))}];\n"
        f"pub(super) const NODES: &[(u8, f32, i16, i16)] = &[{', '.join(f'({f}, {number(t)}, {a}, {b})' for f, t, a, b in nodes)}];\n"
        f"pub(super) const LEAVES: &[f32] = &[{', '.join(number(v) for v in leaves)}];\n", encoding="utf-8", newline="\n")
    print("wrote", RUST / "file_weights.rs", (RUST / "file_weights.rs").stat().st_size, "bytes")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    now, rows = Now(), load(args.data)
    for row in rows:
        row["H"] = features(row, now)
    fold = np.array([int(hashlib.md5(row["repo"].lower().encode()).hexdigest(), 16) % 5 for row in rows])
    scores = [None] * len(rows)
    for part in range(5):
        model = fit([row for row, of in zip(rows, fold) if of != part])
        for at in np.flatnonzero(fold == part):
            scores[at] = model.predict(rows[at]["H"])
    names = ("hit@1", "hit@5", "hit@10", "recall@10", "MRR")
    before, after = grade(rows, [row["F"] @ now.files for row in rows]), grade(rows, scores)
    print(len(rows), "issues,", len({row["repo"] for row in rows}), "repositories, cross-validated by repository")
    for tag, graded in (("by the file alone", before), ("with its functions", after)):
        print(f"{tag:20}", "  ".join(f"{name} {100 * value:.1f}" for name, value in zip(names, graded.mean(0))))
    by_language = collections.defaultdict(list)
    for at, row in enumerate(rows):
        by_language[row["lang"]].append(at)
    for language, places in sorted(by_language.items()):
        print(f"  {language:8}{len(places):5}  hit@1 {100 * before[places, 0].mean():.1f} -> {100 * after[places, 0].mean():.1f}  hit@5 {100 * before[places, 1].mean():.1f} -> {100 * after[places, 1].mean():.1f}")
    times = scale(rows, scores)
    print("scale", round(times, 2))
    if args.write:
        write(fit(rows), times)
    return 0


if __name__ == "__main__":
    sys.exit(main())
