"""Which files does a real issue want changed? usage: localise.py <label> <codaris> <per-repo> [tools,...] [split]
Each issue is asked of the repository at the parent commit of its fix. Truth: the source files the fix edited (tests left out)."""
import json, math, os, re, subprocess, sys, time, random, collections, shutil
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
B = Path.home() / "bench"; OUT = B / "answers"; OUT.mkdir(exist_ok=True); WORK = B / "trees"; WORK.mkdir(exist_ok=True)
label, codaris, per = sys.argv[1], sys.argv[2], int(sys.argv[3])
tools = sys.argv[4].split(",") if len(sys.argv) > 4 else ["context", "locate", "bm25", "rg"]
only = sys.argv[5] if len(sys.argv) > 5 else None
K = 10
EXT = {".rs", ".go", ".java", ".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".cs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".vue", ".svelte", ".mts", ".cts"}
STOP = set("the a an and or but if then else when where while for from to of in on at by with without as is are was were be been being have has had do does did will would should could can may might must not no this that these those it its i you we they my your our he she there here what which who how why so than too very just also only into over under out up down off again more most some any each other same such own all both few new use used using get got make made see try issue bug version please".split())
word = re.compile(r"[A-Za-z_][A-Za-z0-9_]+")
def split_words(t):
    for w in word.findall(t):
        yield w.lower()
        parts = re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", w)
        if len(parts) > 1: yield from (p.lower() for p in parts if len(p) > 1)
def files(tree):
    out = subprocess.run(["git", "-C", tree, "ls-files"], capture_output=True, text=True, errors="replace").stdout.split("\n")
    return [f for f in out if Path(f).suffix.lower() in EXT]
def bm25(tree, text):
    """File-level BM25 (k1 0.9, b 0.4), the plain retriever of the SWE-bench paper, with identifiers split."""
    docs = {}
    for f in files(tree):
        try: docs[f] = collections.Counter(split_words(f + "\n" + (Path(tree) / f).read_text(errors="replace")))
        except OSError: pass
    n = len(docs); size = {f: sum(c.values()) for f, c in docs.items()}; mean = sum(size.values()) / max(1, n)
    q = set(split_words(text)) - STOP; df = {w: sum(w in c for c in docs.values()) for w in q}
    idf = {w: math.log(1 + (n - d + .5) / (d + .5)) for w, d in df.items() if d}
    s = {f: sum(i * c[w] * 1.9 / (c[w] + .9 * (.6 + .4 * size[f] / mean)) for w, i in idf.items() if w in c) for f, c in docs.items()}
    return sorted(s, key=lambda f: -s[f])[:K]
def rg(tree, text):
    """What an agent's grep gives: the report's rarest names, files by how many of them they hold."""
    names = [w for w in dict.fromkeys(word.findall(text)) if len(w) > 3 and w.lower() not in STOP][:60]
    hit = {}
    r = subprocess.run(["rg", "-o", "-w", "--no-heading", "--no-line-number", "-N", "-F", "--no-messages", *sum((["-e", w] for w in names), []), "."], cwd=tree, capture_output=True, text=True, errors="replace").stdout
    for row in r.split("\n"):
        f, _, w = row.rpartition(":")
        if Path(f).suffix.lower() in EXT: hit.setdefault(w, set()).add(f[2:])
    s = collections.Counter()
    for w, fs in hit.items():
        for f in fs: s[f] += 1 / len(fs)
    return [f for f, _ in s.most_common(K)]
def run_codaris(kind):
    def ask(tree, text):
        env = dict(os.environ, XDG_DATA_HOME=str(WORK / ("data-" + label)))
        if kind == "locate":
            r = subprocess.run([codaris, "locate", "-", "--limit", "40", "--json"], cwd=tree, input=text, capture_output=True, text=True, env=env, timeout=300)
            rows = json.loads(r.stdout)["functions"] if r.returncode == 0 else []
        elif kind == "context":
            r = subprocess.run([codaris, "context", text[:6000], "--budget", "8000", "--json"], cwd=tree, capture_output=True, text=True, env=env, timeout=300)
            rows = json.loads(r.stdout)["evidence"] if r.returncode == 0 else []
        else:
            r = subprocess.run([codaris, "rank", text[:6000]], cwd=tree, capture_output=True, text=True, env=env, timeout=300)
            rows = [{"path": l.split(":")[0]} for l in r.stdout.split("\n") if "  score=" in l]
        if r.returncode: return ["!" + r.stderr[-200:]]
        return list(dict.fromkeys(x["path"] for x in rows))[:K]
    return ask
def prepare(tree):
    env = dict(os.environ, XDG_DATA_HOME=str(WORK / ("data-" + label)))
    return subprocess.run([codaris, "index"], cwd=tree, capture_output=True, text=True, env=env, timeout=600)
TOOLS = {"bm25": bm25, "rg": rg, "locate": run_codaris("locate"), "context": run_codaris("context"), "rank": run_codaris("rank")}
def repo(f):
    rows = json.loads(f.read_text())[:per]
    if not rows or only and rows[0]["split"] != only: return
    name = f.stem; tree = str(WORK / f"{label}-{name}")
    if not Path(tree).exists(): subprocess.run(["git", "clone", "-q", "--shared", "--no-checkout", str(B / "repos" / name), tree], check=True)
    for t in tools: (OUT / (label if t in ("locate", "context", "rank") else "rival") / t).mkdir(parents=True, exist_ok=True)
    for r in rows:
        todo = [t for t in tools if not (OUT / (label if t in ("locate", "context", "rank") else "rival") / t / (r["id"].replace("/", "_") + ".json")).exists()]
        if not todo: continue
        subprocess.run(["git", "-C", tree, "checkout", "-qf", r["base"]], check=True); subprocess.run(["git", "-C", tree, "clean", "-qfdx"])
        t0 = time.time()
        if set(todo) & {"locate", "context", "rank"}: prepare(tree)
        ready = time.time() - t0
        for t in todo:
            t0 = time.time()
            try: got = TOOLS[t](tree, r["text"])
            except Exception as e: got = ["!" + repr(e)[:200]]
            (OUT / (label if t in ("locate", "context", "rank") else "rival") / t / (r["id"].replace("/", "_") + ".json")).write_text(json.dumps({"got": got, "s": time.time() - t0, "ready": ready}))
    print(name, flush=True)
if __name__ == "__main__":
    with ThreadPoolExecutor(int(os.environ.get("JOBS", "3"))) as pool: list(pool.map(repo, sorted((B / "pairs").glob(os.environ.get("ONLY", "*") + ".json"))))
