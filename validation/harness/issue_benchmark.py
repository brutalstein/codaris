#!/usr/bin/env python3
"""Real issues: does a tool name the files that the fix changed, and what of the changed lines does it show for how many tokens?

    pip install pyarrow numpy tokenizers
    python issue_benchmark.py read  WORK multi=multilingual.parquet lite=lite.parquet loc=loc-bench.parquet
    python issue_benchmark.py fetch WORK                       # the repositories at the commits before the fixes, about 5 GB
    python issue_benchmark.py ask   WORK codaris --exe target/release/codaris [--shard 0/4]
    python issue_benchmark.py ask   WORK semble --python <venv with semble>/bin/python
    python issue_benchmark.py ask   WORK bm25,rg,repowise --repowise <venv>/bin/repowise
    python issue_benchmark.py score WORK codaris semble [--sets multi,lite] [--languages]

Sets: SWE-bench/SWE-bench_Multilingual, SWE-bench/SWE-bench_Lite and czlll/Loc-Bench_V1 of Hugging Face, `test` split. Any file with the
columns `repo`, `instance_id`, `base_commit`, `patch` and `problem_statement` works. The issue's text is the question, the files its fix edits
are the truth (no tests, no new files). Every issue is asked of its own tree, indexed from nothing. `measured_repositories.json` names the
projects that Codaris was tuned on.

Files are ordered as an answer brings them (hit@k, MRR@10). For tokens the answer is read from the top until the budget is used: a file counts
when it is named, a line when it is printed. A tool that only names files is charged for reading them whole. Tokens: o200k_base.
Differences come with 95% intervals over whole projects.
"""

from __future__ import annotations

import argparse
import collections
import json
import math
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from mine_issues import SOURCE, changed

BUDGETS = (1000, 2000, 4000, 8000)
LANGUAGE = {".rs": "Rust", ".go": "Go", ".java": "Java", ".c": "C", ".h": "C", ".cc": "C++", ".cpp": "C++", ".cxx": "C++", ".hpp": "C++", ".hh": "C++",
            ".cs": "C#", ".ts": "TypeScript", ".tsx": "TypeScript", ".vue": "TypeScript", ".js": "JavaScript", ".jsx": "JavaScript", ".mjs": "JavaScript",
            ".svelte": "JavaScript", ".py": "Python", ".php": "PHP", ".rb": "Ruby", ".kt": "Kotlin"}
STOP = set("the and for with that this from are was not but have has when then else into over under you your our can will would should could "
           "does did issue bug version please use used using get got see new".split())
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]+")
SEMBLE = """import json, sys, time
from semble import SembleIndex
question = sys.stdin.read()
start = time.time(); index = SembleIndex.from_path(sys.argv[1]); indexed = time.time() - start
index.search("warm up", top_k=5)
start = time.time(); found = index.search(question, top_k=50); asked = time.time() - start
print("@@" + json.dumps([indexed, asked, [[r.chunk.file_path, r.chunk.start_line, r.chunk.end_line] for r in found]]))"""


def read(work: Path, sets: list[str]) -> None:
    import pyarrow.parquet

    issues = []
    for one in sets:
        name, path = one.split("=", 1)
        for row in pyarrow.parquet.read_table(path).to_pylist():
            gold, lines = changed(row["patch"])
            if gold and row["problem_statement"]:
                kinds = collections.Counter(LANGUAGE.get(Path(file).suffix, "C") for file in gold)
                issues.append({"id": row["instance_id"], "set": name, "repo": row["repo"], "base": row["base_commit"], "text": row["problem_statement"],
                               "gold": gold, "lines": lines, "language": kinds.most_common(1)[0][0]})
    work.mkdir(parents=True, exist_ok=True)
    (work / "issues.json").write_text(json.dumps(issues), encoding="utf-8")
    print(len(issues), "issues of", len({i["repo"] for i in issues}), "projects")


def load(work: Path, sets: str | None = None) -> list[dict]:
    issues = json.loads((work / "issues.json").read_text(encoding="utf-8"))
    return [i for i in issues if not sets or i["set"] in sets.split(",")]


def bare(work: Path, repo: str) -> Path:
    return work / "bare" / repo.replace("/", "__")


def fetch(work: Path) -> None:
    for repo in sorted({i["repo"] for i in load(work)}):
        store = bare(work, repo)
        if not store.exists():
            subprocess.run(["git", "init", "-q", "--bare", str(store)], check=True)
        for base in dict.fromkeys(i["base"] for i in load(work) if i["repo"] == repo):
            if subprocess.run(["git", "-C", str(store), "cat-file", "-e", base + "^{tree}"], capture_output=True).returncode:
                got = subprocess.run(["git", "-C", str(store), "fetch", "-q", "--depth", "1", "--no-tags", f"https://github.com/{repo}", base],
                                     capture_output=True, env={**os.environ, "GIT_TERMINAL_PROMPT": "0"})
                if got.returncode:
                    print("gone:", repo, base[:10], flush=True)


def words(text: str):
    for word in WORD.findall(text):
        yield word.lower()
        parts = re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", word)
        if len(parts) > 1:
            yield from (part.lower() for part in parts if len(part) > 1)


def sources(tree: Path) -> list[str]:
    listed = subprocess.run(["git", "-C", str(tree), "ls-files"], capture_output=True, text=True, errors="replace").stdout.split("\n")
    return [file for file in listed if Path(file).suffix in SOURCE]


def bm25(tree: Path, text: str) -> list[str]:
    """Whole files by BM25 (k1 0.9, b 0.4), names split into their words: the plain retriever of the SWE-bench paper."""
    held = {}
    for file in sources(tree):
        try:
            held[file] = collections.Counter(words(file + "\n" + (tree / file).read_text(encoding="utf-8", errors="replace")))
        except OSError:
            continue
    size = {file: sum(count.values()) for file, count in held.items()}
    mean = sum(size.values()) / max(1, len(size))
    score = collections.Counter()
    for word in set(words(text)) - STOP:
        having = [file for file, count in held.items() if word in count]
        worth = math.log(1 + (len(held) - len(having) + 0.5) / (len(having) + 0.5))
        for file in having:
            count = held[file][word]
            score[file] += worth * count * 1.9 / (count + 0.9 * (0.6 + 0.4 * size[file] / mean))
    return [file for file, _ in score.most_common(10)]


def ripgrep(tree: Path, text: str) -> list[str]:
    """What a search for the names in the report gives: files by how many of the rarest they hold."""
    names = [name for name in dict.fromkeys(WORD.findall(text)) if len(name) > 3 and name.lower() not in STOP][:60]
    wanted = [part for name in names for part in ("-e", name)]
    rows = subprocess.run(["rg", "-o", "-w", "--no-heading", "-N", "-F", "--no-messages", *wanted, "."], cwd=tree, capture_output=True, text=True, errors="replace").stdout
    holding = collections.defaultdict(set)
    for row in rows.split("\n"):
        file, _, name = row.rpartition(":")
        if Path(file).suffix in SOURCE:
            holding[name].add(file[2:])
    score = collections.Counter()
    for files in holding.values():
        for file in files:
            score[file] += 1 / len(files)
    return [file for file, _ in score.most_common(10)]


class Counter:
    """Tokens of texts."""

    def __init__(self) -> None:
        from tokenizers import Tokenizer

        self.of = Tokenizer.from_pretrained("Xenova/gpt-4o")

    def __call__(self, texts: list[str]) -> list[int]:
        return [len(one.ids) for one in self.of.encode_batch(texts, add_special_tokens=False)]


def places(tree: Path, found: list, count: Counter) -> list:
    """Units `[path, first line, last line, tokens]` of places in files; the whole file where no line is given."""
    units, texts = [], []
    for file, first, last in found:
        try:
            lines = (tree / file).read_text(encoding="utf-8", errors="replace").split("\n")
        except OSError:
            continue
        first, last = (first, min(last, len(lines))) if first else (1, len(lines))
        units.append([file, first, last])
        texts.append(f"{file}:{first}-{last}\n" + "\n".join(lines[first - 1:last])[:400_000])
    return [[*unit, tokens] for unit, tokens in zip(units, count(texts))]


def printed(answer: str, count: Counter) -> list:
    """The units of an answer of Codaris, line by line: headings name places, what is indented below is their text."""
    lines, units, at = answer.split("\n"), [], None
    for line, tokens in zip(lines, count([line + "\n" for line in lines])):
        heading = re.match(r"^\w+ (\S+?):(\d+)(?:-\d+)?(?: \[.*)?$", line)
        if heading:
            at = [heading[1], int(heading[2]) - 1]
            units.append([heading[1], 0, 0, tokens])
        elif at and (line.startswith("  ") or not line.strip()):
            at[1] += 1
            units.append([at[0], at[1], at[1], tokens])
        else:
            at = None
            named = re.findall(r"[\w./+@$~()\[\]-]+\.\w+", line)
            units.append(["|".join(name for name in named if Path(name).suffix in SOURCE), 0, 0, tokens])
    return units


def repowise(exe: str, embedder: str, tree: Path, text: str, env: dict, count: Counter) -> dict:
    """Its index without prose or a model, and what its server's search for code gives. Without the history: it would run git for every file, for
    minutes on a large project, and its search has none here for any tool."""
    shutil.rmtree(tree / ".git", ignore_errors=True)
    env = {**env, "REPOWISE_SKIP_EDITOR_SETUP": "1"}
    quiet = ["--no-prose", "--no-editor-setup", "--no-hook", "--no-distill-hook", "--no-claude-md", "--no-agents", "--embedder", embedder, "-y", "."]
    subprocess.run([exe, "telemetry", "disable"], cwd=tree, env=env, capture_output=True, timeout=120)
    start = time.time()
    subprocess.run([exe, "init", *quiet], cwd=tree, env=env, capture_output=True, check=True, timeout=1800)
    indexed = time.time() - start
    server = subprocess.Popen([exe, "mcp", "--tools", "standard"], cwd=tree, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)

    def call(number: int, method: str, params: dict) -> dict:
        server.stdin.write(json.dumps({"jsonrpc": "2.0", "id": number, "method": method, "params": params}) + "\n")
        server.stdin.flush()
        for line in server.stdout:
            if line.startswith("{") and json.loads(line).get("id") == number:
                return json.loads(line)
        raise RuntimeError("the server ended")

    try:
        call(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})
        server.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        call(2, "tools/call", {"name": "search_codebase", "arguments": {"query": "warm up", "limit": 5}})
        start = time.time()
        answer = call(3, "tools/call", {"name": "search_codebase", "arguments": {"query": text, "limit": 20}})
        asked = time.time() - start
    finally:
        server.kill()
    found = json.loads(answer["result"]["content"][0]["text"])
    listed = [one.get("path") for part in ("candidates", "results", "lines") for one in found.get(part) or []]
    files = [file for file in dict.fromkeys(listed) if file and (tree / file).is_file()][:20]
    return {"files": files, "indexed": indexed, "asked": asked, "units": places(tree, [[file, 0, 0] for file in files], count)}


def ask_one(tool: str, tree: Path, text: str, env: dict, args, count: Counter) -> dict:
    def run(command: list[str], given: str | None = None) -> str:
        done = subprocess.run(command, cwd=tree, env=env, input=given, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=900)
        if done.returncode:
            raise RuntimeError(done.stderr[-300:])
        return done.stdout

    if tool == "codaris":
        exe = str(Path(args.exe).resolve())
        start = time.time()
        run([exe, "index"])
        indexed, start = time.time() - start, time.time()
        # A command line takes no more than this of a report.
        full = json.loads(run([exe, "context", text[:6000], "--budget", "8000", "--json"]))
        asked = time.time() - start
        budgets = {str(b): printed(run([exe, "context", text[:6000], "--budget", str(b)]), count) for b in BUDGETS}
        return {"files": list(dict.fromkeys(e["path"] for e in full["evidence"]))[:20], "indexed": indexed, "asked": asked, "budgets": budgets}
    if tool == "semble":
        indexed, asked, found = json.loads(run([args.python, "-c", SEMBLE, str(tree)], text).rsplit("@@", 1)[1])
        found = [[os.path.relpath(file, tree) if os.path.isabs(file) else file, first, last] for file, first, last in found]
        return {"files": list(dict.fromkeys(file for file, *_ in found))[:20], "indexed": indexed, "asked": asked, "units": places(tree, found, count)}
    if tool == "repowise":
        return repowise(args.repowise, args.embedder, tree, text, env, count)
    start = time.time()
    files = {"bm25": bm25, "rg": ripgrep}[tool](tree, text)
    return {"files": files, "indexed": 0, "asked": time.time() - start, "units": places(tree, [[file, 0, 0] for file in files], count)}


def ask(work: Path, tools: list[str], args) -> None:
    count, (mine, of) = Counter(), map(int, args.shard.split("/"))
    only = set(Path(args.only).read_text().split()) if args.only else None
    chosen = [i for i in load(work, args.sets) if only is None or i["id"] in only]
    for issue in sorted(chosen, key=lambda i: i["repo"])[mine::of]:
        room = Path(tempfile.mkdtemp(prefix="issue-"))
        try:
            tree = room / "tree"
            subprocess.run(["git", "init", "-q", str(tree)], check=True)
            (tree / ".git/objects/info/alternates").write_text(str(bare(work, issue["repo"]).resolve() / "objects") + "\n")
            if subprocess.run(["git", "-C", str(tree), "checkout", "-qf", issue["base"]], capture_output=True).returncode:
                continue
            env = {**os.environ, "CODARIS_STATE_DIR": str(room / "state"), "SEMBLE_CACHE_LOCATION": str(room / "semble")}
            for tool in tools:
                to = work / "answers" / (args.label or tool) / (re.sub(r"\W", "_", issue["id"]) + ".json")
                if not to.exists():
                    to.parent.mkdir(parents=True, exist_ok=True)
                    to.write_text(json.dumps(ask_one(tool, tree, issue["text"], env, args, count)))
        finally:
            shutil.rmtree(room, ignore_errors=True)


def order(files: list[str], gold: list[str]) -> list[float]:
    place = next((n for n, file in enumerate(files[:10]) if file in gold), 99)
    return [place < 1, place < 5, place < 10, set(gold) <= set(files[:10]), 1 / (place + 1) if place < 10 else 0]


def seen(units: list, gold: list[str], lines: dict, budget: int) -> list[float]:
    left, files, shown = budget, set(), collections.defaultdict(set)
    for named, first, last, tokens in units:
        if left <= 0:
            break
        part, left = min(1, left / max(tokens, 1)), left - tokens
        for name in named.split("|"):
            hit = [g for g in gold if g == name]
            files |= set(hit)
            if hit and first:
                end = first + int((last - first + 1) * part)
                shown[hit[0]] |= {line for line in lines.get(hit[0], ()) if first <= line < end or first == line == last}
    total = sum(map(len, lines.values()))
    return [len(files) / len(gold), sum(map(len, shown.values())) / total if total else 0, bool(any(shown.values()))]


def score(work: Path, labels: list[str], args) -> dict:
    import numpy

    rows = []
    for issue in load(work, args.sets):
        paths = [work / "answers" / label / (re.sub(r"\W", "_", issue["id"]) + ".json") for label in labels]
        if all(path.exists() for path in paths):
            rows.append((issue, [json.loads(path.read_text()) for path in paths]))
    names = ["hit@1", "hit@5", "hit@10", "all@10", "MRR"] + [f"{what}@{b}" for b in BUDGETS for what in ("named", "lines", "issues")]

    def values(issue: dict, answer: dict) -> list[float]:
        out = order(answer["files"], issue["gold"])
        for budget in BUDGETS:
            units = answer["budgets"][str(budget)] if "budgets" in answer else answer["units"]
            out += seen(units, issue["gold"], issue["lines"], budget)
        return out

    table = numpy.array([[values(issue, answer) for answer in answers] for issue, answers in rows], float) * 100
    result, groups = {}, {"all": range(len(rows))}
    for name in sorted({i["set"] for i, _ in rows}):
        groups[name] = [n for n, (i, _) in enumerate(rows) if i["set"] == name]
    if args.languages:
        for name in sorted({i["language"] for i, _ in rows}):
            groups[name] = [n for n, (i, _) in enumerate(rows) if i["language"] == name]
    for group, chosen in groups.items():
        chosen = list(chosen)
        project = numpy.unique([rows[n][0]["repo"].lower() for n in chosen], return_inverse=True)[1]
        draws = numpy.random.default_rng(0).integers(0, project.max() + 1, (2000, project.max() + 1))
        size = numpy.bincount(project)[draws].sum(1)
        result[group] = {"issues": len(chosen), "projects": int(project.max()) + 1, "tools": {}}
        for column, label in enumerate(labels):
            mine = table[chosen, column]
            entry = {name: round(float(mine[:, k].mean()), 1) for k, name in enumerate(names)}
            entry["asked_ms"] = round(1000 * float(numpy.median([rows[n][1][column]["asked"] for n in chosen])))
            if column:
                lead = table[chosen, 0] - mine
                sums = numpy.stack([numpy.bincount(project, lead[:, k]) for k in range(len(names))])[:, draws].sum(2) / size
                entry["first leads by"] = {name: [round(float(x), 1) for x in (lead[:, k].mean(), *numpy.percentile(sums[k], [2.5, 97.5]))]
                                           for k, name in enumerate(names)}
            result[group]["tools"][label] = entry
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=["read", "fetch", "ask", "score"])
    parser.add_argument("work", type=Path)
    parser.add_argument("what", nargs="*")
    parser.add_argument("--exe", default="target/release/codaris")
    parser.add_argument("--python", default="python3")
    parser.add_argument("--repowise", default="repowise")
    parser.add_argument("--embedder", default="mock", help="of Repowise: mock is what it takes without a key, fastembed a local model")
    parser.add_argument("--only", help="ids of issues, one to a line")
    parser.add_argument("--label")
    parser.add_argument("--sets")
    parser.add_argument("--shard", default="0/1")
    parser.add_argument("--languages", action="store_true")
    args = parser.parse_args()
    if args.step == "read":
        read(args.work, args.what)
    elif args.step == "fetch":
        fetch(args.work)
    elif args.step == "ask":
        ask(args.work, [tool for one in args.what for tool in one.split(",")], args)
    else:
        print(json.dumps(score(args.work, args.what, args), indent=1))


if __name__ == "__main__":
    main()
