"""Paired Windows diagnostic for unchanged scans on a synthetic 10k-file corpus."""
import argparse
import hashlib
import json
import os
import platform
import random
import subprocess
import tempfile
import time
from pathlib import Path

from production_bench import generate_polyglot_repo
from common import isolated_env


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tree_digest(root):
    h = hashlib.sha256()
    for path in sorted(p for p in root.rglob("*") if p.is_file()):
        h.update(path.relative_to(root).as_posix().encode())
        h.update(bytes.fromhex(digest(path)))
    return h.hexdigest()


def commit(checkout):
    return subprocess.check_output(["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True).strip()


def clean(checkout):
    return not subprocess.check_output(["git", "-C", str(checkout), "status", "--porcelain", "--untracked-files=no"], text=True).strip()


def timed(exe, corpus, state):
    start = time.perf_counter()
    proc = subprocess.run([str(exe), "index"], cwd=corpus, env=isolated_env(state), capture_output=True, text=True)
    elapsed = round((time.perf_counter() - start) * 1000, 3)
    if proc.returncode:
        raise RuntimeError(f"{exe}: exit {proc.returncode}: {proc.stderr[-500:]}")
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline-checkout", type=Path, required=True)
    parser.add_argument("--candidate-checkout", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("this diagnostic measures the conservative Windows fallback")
    paths = {
        "baseline": args.baseline_checkout.resolve(strict=True),
        "candidate": args.candidate_checkout.resolve(strict=True),
    }
    if not all(clean(checkout) for checkout in paths.values()):
        parser.error("both source checkouts must be clean")
    build = {}
    binaries = {}
    for name, checkout in paths.items():
        command = ["cargo", "build", "--locked", "--release", "-p", "codaris"]
        result = subprocess.run(command, cwd=checkout, capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(f"{name} build failed: {result.stderr[-1000:]}")
        exe = checkout / "target" / "release" / "codaris.exe"
        build[name] = {"command": command, "exit_code": result.returncode}
        binaries[name] = {"source_commit": commit(checkout), "checkout_clean": clean(checkout),
                          "binary_sha256": digest(exe), "cargo_lock_sha256": digest(checkout / "Cargo.lock")}
        paths[name] = (checkout, exe)
    rng = random.Random(2718)
    with tempfile.TemporaryDirectory(prefix="codaris-paired-") as tmp:
        base = Path(tmp)
        corpus = base / "corpus"
        generate_polyglot_repo(corpus, 10000)
        corpus_hash = tree_digest(corpus)
        for name, (_, exe) in paths.items():
            timed(exe, corpus, base / f"{name}-state")
        pairs = []
        orders = [["baseline", "candidate"] for _ in range(10)] + [["candidate", "baseline"] for _ in range(10)]
        rng.shuffle(orders)
        for order in orders:
            result = {}
            for name in order:
                result[name] = timed(paths[name][1], corpus, base / f"{name}-state")
            pairs.append({"order": order, **result})
        assert tree_digest(corpus) == corpus_hash
    differences = [p["candidate"] - p["baseline"] for p in pairs]
    means = [sum(rng.choices(differences, k=len(differences))) / len(differences) for _ in range(10000)]
    means.sort()
    report = {
        "suite": "windows-unchanged-reconcile-diagnostic-v1",
        "platform": platform.platform(),
        "cpu": os.environ.get("PROCESSOR_IDENTIFIER"),
        "logical_cpus": os.cpu_count(),
        "rustc": subprocess.check_output(["rustc", "-vV"], text=True).strip(),
        "cargo": subprocess.check_output(["cargo", "--version"], text=True).strip(),
        "corpus_files": 10000,
        "corpus_sha256": corpus_hash,
        "generator_sha256": digest(Path(__file__).with_name("production_bench.py")),
        "harness_sha256": digest(Path(__file__)),
        "seed": 2718,
        "builds": build,
        "binaries": binaries,
        "pairs_ms": pairs,
        "mean_difference_ms": sum(differences) / len(differences),
        "paired_bootstrap_95pct_mean_difference_ms": [means[249], means[9749]],
        "limitations": ["one Windows host", "synthetic corpus", "process startup included", "no cross-platform performance inference"],
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({k: report[k] for k in ("mean_difference_ms", "paired_bootstrap_95pct_mean_difference_ms")}, indent=2))


if __name__ == "__main__":
    main()
