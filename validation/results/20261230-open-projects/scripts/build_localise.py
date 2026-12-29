"""Issue text -> files its fix changed, the repository at the fix's parent commit (the SWE-bench recipe).
A pair counts when the merged pull request closes the issue in words, git holds its commit, and it edits 1-10 existing non-test source files."""
import json, re, subprocess, sys, random
from pathlib import Path
B = Path.home() / "bench"
EXT = {"rust": (".rs",), "go": (".go",), "java": (".java",), "c": (".c", ".h"), "cpp": (".cc", ".cpp", ".cxx", ".h", ".hpp"), "csharp": (".cs",),
       "ts": (".ts", ".tsx", ".js", ".vue"), "js": (".js", ".mjs", ".cjs", ".ts", ".svelte"), "python": (".py",)}
CLOSES = re.compile(r"\b(?:fix(?:e[sd])?|close[sd]?|resolve[sd]?)\b:?\s+(?:https://github\.com/([\w.-]+/[\w.-]+)/issues/|#)(\d+)", re.I)
TEST = re.compile(r"(^|/)(tests?|testing|spec|specs|__tests__|testdata|fixtures|examples?|benches|benchmarks?|docs?)(/|$)|(_test\.go|\.(test|spec)\.\w+|Tests?\.(java|cs)|(^|/)test_[^/]*\.py)$", re.I)
def git(repo, *a): return subprocess.run(["git", "-C", str(repo), *a], capture_output=True, text=True, errors="replace").stdout
def build(line):
    p = line.split(); lang, split, name = p[0], p[1], p[2]
    f = B / "issues" / (name.replace("/", "_") + ".json"); repo = B / "repos" / name.replace("/", "_"); to = B / "pairs" / f.name
    if not f.exists(): return f"{name} not collected"
    if to.exists(): return f"{name} {len(json.loads(to.read_text()))} kept"
    got = json.loads(f.read_text()); issues = {v["number"]: v for k, v in got.items() if k.startswith("issue")}
    want = {}
    for k, v in got.items():
        if not k.startswith("pr"): continue
        refs = {int(n) for r, n in CLOSES.findall((v["title"] or "") + "\n" + (v["body"] or "")) if not r or r.lower() == name.lower()}
        refs = [n for n in refs if n in issues]
        if len(refs) == 1: want[v["number"]] = refs[0]
    rows, seen = [], set()
    for row in git(repo, "log", "--first-parent", "--format=%H\t%P\t%s").split("\n"):
        if row.count("\t") < 2: continue
        h, par, s = row.split("\t", 2)
        m = re.search(r"\(#(\d+)\)\s*$|^Merge pull request #(\d+)", s)
        n = int(m[1] or m[2]) if m and par else None
        if n not in want or want[n] in seen: continue
        i, par = issues[want[n]], par.split()[0]
        files = [x.split("\t") for x in git(repo, "diff", "--name-status", "--no-renames", par, h).split("\n")]
        gold = sorted(x[1] for x in files if x[0] == "M" and x[1].endswith(EXT[lang]) and not TEST.search(x[1]))
        if not 1 <= len(gold) <= 10 or len(i["body"] or "") < 80: continue
        seen.add(want[n]); text = i["title"] + "\n" + i["body"]
        rows.append({"id": f"{name}#{want[n]}", "lang": lang, "split": split, "repo": name, "base": par, "fix": h, "title": i["title"], "text": text, "gold": gold,
                     "named": any(g.rsplit("/", 1)[-1] in text for g in gold)})
    to.write_text(json.dumps(rows))
    return f"{lang:7}{split:5}{name:32}{len(rows):4} pairs, {sum(r['named'] for r in rows)} name a fixed file"
if __name__ == "__main__":
    from concurrent.futures import ThreadPoolExecutor
    with ThreadPoolExecutor(6) as pool:
        for r in pool.map(build, [l for l in (B / "repos.txt").read_text().splitlines() if l.strip()]): print(r, flush=True)
