"""Codaris's bound calls against a compiler's, call by call. usage: score.py <repository> <referee.json> <sites.tsv> [n kind]
sites.tsv: `cargo run --release -p codaris-semantics --example systems -- <repository> --sites`. With `n kind` it shows misses.
own: the compiler binds the call to a function written in the project. right: Codaris names that very definition (or one of the set it calls run-time targets)."""
import json, sys, collections
REPO = sys.argv.pop(1)
o = json.load(open(sys.argv[1])); files = set(o["files"])
mine = collections.defaultdict(list)
# Ruby's referee watches the tests run: what it saw may replace the method that is named, which counts and is told apart.
ruby = any(f.endswith(".rb") for f in files); inst = {}
for row in open(sys.argv[2]):
    p = row.rstrip("\n").split("\t")
    if len(p) < 6: continue
    mine[(p[0], int(p[1]), p[2])].append((p[3], [t.rsplit(":", 2) for t in p[4].split(",") if t], p[5]))
    if len(p) > 6 and p[6]: inst[id(mine[(p[0], int(p[1]), p[2])][-1])] = [t.rsplit(":", 2) for t in p[6].split(",")]
# javac calls a constructor by its class; Codaris keeps what is written (`this(…)`, an enum constant). Same line, same target counts.
at = collections.defaultdict(list)
for (f, l, n), rows in mine.items(): at[(f, l)] += [r for r in rows if r[0] == "Known"]
def hit(target, tos): return any(t[0] == target[0] and int(t[1]) - 3 <= target[1] <= int(t[2]) for t in tos)
C = collections.Counter(); bad = collections.defaultdict(list)
truth = collections.defaultdict(list)
import re, pathlib
root = pathlib.Path(REPO); texts = {}
def spelled(f, line, name):
    if f not in texts: texts[f] = (root / f).read_text(errors="replace").split("\n")
    row = " ".join(texts[f][line - 1:line + 1]) if line <= len(texts[f]) else ""
    return re.search(r"\b" + re.escape(name) + r"\s*[(<{]", row)
for f, line, name, to, frm in o["sites"]:
    if "units" in o:
        # libclang also lists operators and constructors nobody wrote as a call.
        if not re.match(r"\w+$", name) or not spelled(f, line, name): C["not written"] += 1; continue
        to = to if len(to) > 1 and any(isinstance(t, list) for t in to) else to[0]
        if isinstance(to, list) and isinstance(to[0], list): to = [t for t in to if isinstance(t, list)]; to = to if len(to) > 1 else to[0]
    if ruby and not (root / f).is_file(): continue
    if ruby and isinstance(to, list) and to[0].startswith("<"): to = "library"
    if ruby:
        # Ruby itself calls to_s, <=>, method_missing and the like: only what is written on the line can be asked for.
        if f not in texts: texts[f] = (root / f).read_text(errors="replace").split("\n")
        near = " ".join(texts[f][max(0, line - 1):line + 2])
        word = {"initialize": r"\bnew\b|\bsuper\b|\bbuild\b", "[]": r"\w\[|\]\[|\)\[", "[]=": r"\]\s*\S?="}.get(name, (r"(?<![\w])" if name[0].isalpha() or name[0] == "_" else "") + re.escape(name.rstrip("=") if name[0].isalpha() else name) + (r"\b" if name[-1].isalnum() else ""))
        if line < 1 or not (re.search(word, near) or "super" in near): C["not written"] += 1; continue
        if to == "library" and name == "new": continue
    if isinstance(to, list) and to and not isinstance(to[0], str):
        if len(to) > 1: C["ambiguous"] += 1; continue
        to = to[0]
    if isinstance(to, list) and to and isinstance(to[0], str) and to[0].startswith("../"): to = "library"
    truth[(f, line, name)].append(to)
for key, tos in truth.items():
    got = mine.get(key, [])
    # Calls of one name on one line are paired greedily.
    left = list(got)
    own = [t for t in tos if isinstance(t, list)]
    for t in own:
        C["own"] += 1
        m = next((g for g in left if g[0] == "Known" and hit(t, g[1])), None)
        if ruby and not m:
            m = next((g for g in left if g[0] == "Known" and hit(t, inst.get(id(g), []))), None)
            if m: C["run-time"] += 1
        if m: left.remove(m); C["right"] += 1; C["wide"] += len(m[1]) > 1; continue
        k = next((g for g in left if g[0] == "Known"), None) or (left[0] if left else None)
        if k: left.remove(k)
        if (k is None or ruby) and any(hit(t, g[1] + (inst.get(id(g), []) if ruby else [])) for g in at[key[:2]]): C["right"] += 1; continue
        kind = "no site" if k is None else {"Known": "wrong", "External": "said external", "Unknown": "unknown"}[k[0]]
        C[kind] += 1; bad[kind].append((key, t, k and [":".join(x) for x in k[1]][:3]))
    for t in tos:
        if isinstance(t, list): continue
        g = left.pop(0) if left else None
        if t == "declared": C["declared"] += 1; continue
        if t == "library":
            C["lib"] += 1
            if ruby and g and g[1] and all(re.match(r"\s*(attr|\w+ *= *Struct|def_del)|.*Struct\.new", (root / x[0]).read_text(errors="replace").split("\n")[int(x[1]) - 1]) for x in g[1]): C["lib accessor"] += 1
            elif g and g[0] == "Known": C["lib said own"] += 1; bad["lib said own"].append((key, t, [":".join(x) for x in g[1]][:3]))
            elif g and g[0] == "External": C["lib right"] += 1
known = C["right"] + C["wrong"] + C["lib said own"]
r, p = C["right"] / max(1, C["own"]), C["right"] / max(1, known)
print(f"recall {r:.1%} precision {p:.1%} f1 {2*r*p/max(1e-9,r+p):.1%}", dict(C))
if len(sys.argv) > 3:
    import random; random.Random(3).shuffle(bad[sys.argv[4]])
    names = collections.Counter(b[0][2] for b in bad[sys.argv[4]]); print(names.most_common(25))
    for b in bad[sys.argv[4]][:int(sys.argv[3])]: print(b)
