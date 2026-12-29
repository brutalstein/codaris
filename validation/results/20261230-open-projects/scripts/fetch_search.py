"""Merged pull requests and closed issues of each repository, as GitHub's own search returns them."""
import json, subprocess, sys, time
from pathlib import Path
B = Path.home() / "bench"
KEEP = ("number", "title", "body", "created_at", "closed_at", "state_reason")
def page(q, n):
    for wait in (0, 20, 40, 60):
        time.sleep(wait)
        r = subprocess.run(["gh", "api", "-X", "GET", "search/issues", "-f", "q=" + q, "-f", "per_page=100", "-f", f"page={n}",
                            "-f", "sort=created", "-f", "order=desc"], capture_output=True, text=True)
        if r.returncode == 0:
            return json.loads(r.stdout)
        print(q, n, r.stderr[:160], flush=True)
    return {"items": []}
repos = [l.split()[2] for l in (B / "repos.txt").read_text().splitlines()]
for repo in repos:
    out = B / "issues" / (repo.replace("/", "_") + ".json")
    if out.exists():
        continue
    got = {}
    for kind, q, pages in (("pr", f"repo:{repo} is:pr is:merged fixes in:body", 3), ("pr", f"repo:{repo} is:pr is:merged closes in:body", 2),
                           ("issue", f"repo:{repo} is:issue is:closed linked:pr", 6)):
        for n in range(1, pages + 1):
            t = time.time()
            d = page(q, n)
            for i in d["items"]:
                got[f"{kind}:{i['number']}"] = {k: i.get(k) for k in KEEP} | {"kind": kind}
            time.sleep(max(0, 2.1 - (time.time() - t)))
            if len(d["items"]) < 100:
                break
    out.write_text(json.dumps(got))
    print(repo, sum(k.startswith("pr") for k in got), sum(k.startswith("issue") for k in got), flush=True)
