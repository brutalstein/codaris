"""usage: localise_score.py <per-repo> <label:tool>... : hit@1/5/10, recall@10, MRR by split, language and whether the issue names a fixed file."""
import json, sys, collections, random
from pathlib import Path
B = Path.home() / "bench"; per = int(sys.argv[1]); cols = sys.argv[2:]
rows = [r for f in sorted((B / "pairs").glob("*.json")) for r in json.loads(f.read_text())[:per]]
def ans(col, r):
    l, t = col.split(":"); p = B / "answers" / l / t / (r["id"].replace("/", "_") + ".json")
    return json.loads(p.read_text()) if p.exists() else None
def one(got, gold):
    rank = next((i for i, g in enumerate(got) if g in gold), 99)
    return [rank < 1, rank < 5, rank < 10, len(set(got[:10]) & set(gold)) / len(gold), 1 / (rank + 1) if rank < 10 else 0]
def table(name, rs):
    rs = [r for r in rs if all(ans(c, r) for c in cols)]
    if not rs: return
    print(f"\n{name} (n={len(rs)})   hit@1  hit@5 hit@10 recall@10  MRR   s/query")
    for c in cols:
        a = [ans(c, r) for r in rs]; m = [one(x["got"], r["gold"]) for x, r in zip(a, rs)]; t = sorted(x["s"] for x in a)
        bad = sum(bool(x["got"]) and x["got"][0].startswith("!") for x in a)
        print(f"  {c:20}" + "  ".join(f"{100*sum(x[i] for x in m)/len(m):5.1f}" for i in range(5)) + f"   {t[len(t)//2]:.2f}" + (f"  {bad} FAILED" if bad else ""))
for split in ("dev", "test"): table(split, [r for r in rows if r["split"] == split])
for lang in sorted({r["lang"] for r in rows}): table("test " + lang, [r for r in rows if r["lang"] == lang and r["split"] == "test"])
for n in (True, False): table("test, issue names a fixed file" if n else "test, issue names none", [r for r in rows if r["named"] == n and r["split"] == "test"])
