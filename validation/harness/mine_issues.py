#!/usr/bin/env python3
"""Works out what competes for real issues in eleven languages, for `fit_files.py` and `fit_lines.py`.

    python validation/harness/mine_issues.py plan --parquet FILE --out DIR
    python validation/harness/mine_issues.py run --out DIR [--workers 4] [--first N]

The issues are those of SWE-rebench-V2 (Nebius, CC-BY-4.0): FILE is its table with the columns named below. Repositories of every measuring set
(`validation/golden/measured_repositories.json`) and the held-out ones of `fault_corpus.json` are left out. Only source is downloaded, at the commit of
the issue, and indexed; no code of a project runs. Needs `cargo build --release -p codaris` and `cargo build --release -p codaris-index --example report_signals --example region_signals`.
"""

import argparse
import collections
import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
QUOTA = {"go": 700, "rust": 700, "java": 500, "php": 500, "kotlin": 320, "c": 230, "cpp": 182, "csharp": 173, "ts": 450, "js": 450, "python": 500}
# Languages with few projects may give more issues of each.
PER_PROJECT = {"c": 14, "cpp": 14, "csharp": 14, "kotlin": 8, "java": 5, "php": 6}
SOURCE = set(".rs .go .java .c .cc .cpp .cxx .h .hpp .hh .hxx .cs .ts .tsx .mts .cts .js .jsx .mjs .cjs .py .pyi .php .rb .kt .kts .vue .svelte".split())
TEST = re.compile(r"(^|/)(tests?|testing|spec|specs|__tests__|testdata|fixtures|examples?|benches|benchmarks?|docs?)(/|$)|(_test\.go|\.(test|spec)\.\w+"
                  r"|Tests?\.(java|cs|php|kt)|_(spec|test)\.rb|(^|/)(androidTest|functionalTest|commonTest|jvmTest)/.*|(^|/)test_[^/]*\.py)$", re.I)
COLUMNS = ["repo", "language", "base_commit", "instance_id", "problem_statement", "patch"]


def left_out() -> set[str]:
    golden = ROOT / "validation/golden"
    held = {repo.lower() for part in json.loads((golden / "measured_repositories.json").read_text()).values() for repo in part}

    def walk(value, inside=False):
        if isinstance(value, dict):
            held.update([value["repo"].lower()] if "repo" in value and (inside or str(value.get("split", "")).startswith("hold")) else [])
            for name, part in value.items():
                walk(part, inside or name.startswith("hold"))
        elif isinstance(value, list):
            for part in value:
                walk(part, inside)
        elif inside and isinstance(value, str) and value.count("/") == 1:
            held.add(value.lower())

    walk(json.loads((golden / "fault_corpus.json").read_text()))
    return held


def changed(patch: str) -> tuple[list[str], dict]:
    """Source files a patch changes, and the old lines it touches in each."""
    gold = sorted({old for old, new in re.findall(r"^--- a/(.+?)\n\+\+\+ (\S+)", patch, re.M)
                   if new != "/dev/null" and Path(old).suffix in SOURCE and not TEST.search(old)})
    lines, file, old = collections.defaultdict(set), None, 0
    for row in patch.split("\n"):
        if row.startswith("--- "):
            file = row[6:] if row.startswith("--- a/") else None
        elif hunk := re.match(r"@@ -(\d+)", row):
            old = int(hunk[1])
        elif file and row and row[0] in "-+ " and not row.startswith("+++"):
            if row[0] == "-" or row[0] == "+" and old > 1:
                lines[file].add(old if row[0] == "-" else old - 1)
            old += row[0] != "+"
    return gold, {path: sorted(touched) for path, touched in lines.items() if path in gold}


def plan(parquet: Path, out: Path) -> None:
    import pyarrow.parquet

    held, rows = left_out(), pyarrow.parquet.read_table(parquet, columns=COLUMNS).to_pylist()
    rows.sort(key=lambda row: hashlib.sha256(row["instance_id"].encode()).hexdigest())
    of_project, of_language, picked = collections.Counter(), collections.Counter(), []
    for row in rows:
        language, text = row["language"], row["problem_statement"] or ""
        full = of_language[language] >= QUOTA.get(language, 0) or of_project[row["repo"]] >= PER_PROJECT.get(language, 4)
        if full or row["repo"].lower() in held or len(text) < 80:
            continue
        gold, lines = changed(row["patch"])
        if 1 <= len(gold) <= 10:
            picked.append({"id": row["instance_id"], "repo": row["repo"], "lang": language, "base": row["base_commit"], "text": text, "gold": gold, "lines": lines})
            of_project[row["repo"]] += 1
            of_language[language] += 1
    out.mkdir(parents=True, exist_ok=True)
    (out / "plan.json").write_text(json.dumps(picked), encoding="utf-8")
    print(len(picked), "issues of", len(of_project), "projects;", dict(of_language), "; left out", len(held))


def mine(job: tuple) -> str:
    issue, out = job
    name = re.sub(r"\W", "_", issue["id"])
    signals, source = out / "x" / f"{name}.npz", out / "t" / f"{name}.json.gz"
    if signals.exists() and source.exists():
        return ""
    room = Path(tempfile.mkdtemp(prefix="mine", dir=out / "tmp"))
    tree, git = room / "tree", ["git", "-C", str(room / "tree")]
    env = {"PATH": os.environ["PATH"], "HOME": str(room), "XDG_DATA_HOME": str(room / "data"), "XDG_CACHE_HOME": str(room / "cache")}

    def run(command: list[str], seconds: int, **more) -> bytes:
        return subprocess.run(command, check=True, capture_output=True, timeout=seconds, **more).stdout

    try:
        run(["git", "init", "-q", str(tree)], 60)
        run([*git, "fetch", "-q", "--depth", "1", "--no-tags", f"https://github.com/{issue['repo']}", issue["base"]], 150)
        run([*git, "-c", "advice.detachedHead=false", "checkout", "-q", "FETCH_HEAD"], 100)
        run([str(out / "bin/codaris"), "index"], 150, cwd=tree, env=env)
        index = next(place for part in ("data", "cache") for place in (room / part).glob("**/index.sqlite3"))
        files, functions = json.loads(run([str(out / "bin/report_signals"), str(index)], 100, input=issue["text"].encode(), env=env))
        fixed, at = np.zeros(len(functions), np.int8), collections.defaultdict(list)
        for place, function in enumerate(functions):
            at[function[0]].append((function[1], function[2], place))
        for path, lines in issue["lines"].items():
            for line in lines:
                if inside := [(last - first, place) for first, last, place in at.get(path, ()) if first <= line <= last]:
                    fixed[min(inside)[1]] = 1
        led = [place for place, function in enumerate(functions) if function[5]]
        segments = json.loads(run([str(out / "bin/region_signals"), str(index)], 100, input=(json.dumps(issue["text"][:6000]) + "\n").encode(), env=env))
        texts = {}

        def text(path: str) -> list[str]:
            if path not in texts:
                here = tree / path
                texts[path] = here.read_text(errors="replace").split("\n") if here.is_file() and not here.is_symlink() else []
            return texts[path]

        # The source of what competes, so that a trial needs no second download.
        with gzip.open(source, "wt", compresslevel=6) as held:
            code = ["\n".join(text(functions[at][0])[max(0, functions[at][1] - 1):functions[at][2]])[:6000] for at in led]
            json.dump({"id": issue["id"], "lang": issue["lang"], "names": [f[3] for f in functions], "spans": [f[1:3] for f in functions], "led": led, "code": code,
                       "repo": issue["repo"], "gold": issue["gold"], "lines": issue["lines"], "segments": segments,
                       "changed": [functions[at][:3] for at in np.flatnonzero(fixed)],
                       "files": [path for path, _ in files], "heads": ["\n".join(text(path))[:3000] for path, _ in files[:40]]}, held)
        np.savez_compressed(
            signals, F=np.array([s for _, s in files], np.float32), fy=np.array([path in issue["gold"] for path, _ in files], np.int8),
            fp=np.array([path for path, _ in files], str), X=np.array([f[4] for f in functions], np.float32), y=fixed, led=np.array(led, int),
            Z=np.array([functions[at][5] for at in led], np.float32), path=np.array([f[0] for f in functions], str), lang=issue["lang"], repo=issue["repo"],
            gold=np.array(issue["gold"], str), id=issue["id"])
        return ""
    except Exception as error:  # a project that is gone or too large is left out, and said
        return f"left out {issue['id']}: {str(error)[:90]} {str(getattr(error, 'stderr', b'') or b'')[-120:]}"
    finally:
        shutil.rmtree(room, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=["plan", "run"])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--parquet", type=Path)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--first", type=int)
    args = parser.parse_args()
    if args.step == "plan":
        plan(args.parquet, args.out)
        return 0
    for name in ("x", "t", "tmp", "bin"):
        (args.out / name).mkdir(parents=True, exist_ok=True)
    for name in ("codaris", "examples/report_signals", "examples/region_signals"):
        shutil.copy2(ROOT / "target/release" / name, args.out / "bin")
    issues = json.loads((args.out / "plan.json").read_text(encoding="utf-8"))[: args.first]
    with ProcessPoolExecutor(args.workers) as pool:
        for done, said in enumerate(pool.map(mine, [(issue, args.out) for issue in issues]), 1):
            if said or done % 100 == 0:
                print(done, said, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
