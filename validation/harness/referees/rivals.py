#!/usr/bin/env python3
"""Call graphs of several tools against a compiler's, on the same projects.

usage: rivals.py read  <repository> <out dir> [--codegraph <bin>] [--repowise <bin>] [--systems <codaris example `systems`>]
       rivals.py score <repository> <referee.json> <out dir>

A tool's graph is a set of edges: a function (file, first and last line) calls a function (file, first and last line). It is read from the tool's
own database after its own full index, so no display limit counts against it. `read` indexes a copy; the repository is only read.

Truth is one call site at a time, as the referee binds it (see README.md). Sites outside functions are left out, since tools differ in what
they take for the caller there.
recall: of the sites bound to a function of the project, those inside a caller that has an edge to that function.
precision: of the edges, those with such a site. An edge is judged when its caller holds sites of the target's name and the referee knows where they
all lead; others are left out. Another function of that name in the right folder (an overload, the twin for another platform) counts as
right here and as wrong in `strict_precision`."""
import argparse, bisect, collections, json, os, re, shutil, sqlite3, subprocess, tempfile, time
from pathlib import Path


def run(command, at, home):
    env = dict(os.environ, HOME=str(home), CODEGRAPH_TELEMETRY="0", DO_NOT_TRACK="1", REPOWISE_TELEMETRY_DISABLED="1", REPOWISE_SKIP_EDITOR_SETUP="1")
    done = subprocess.run([str(c) for c in command], cwd=at, env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=1500)
    if done.returncode:
        raise SystemExit(f"{command[0]}: {done.returncode}\n{(done.stderr or done.stdout)[-600:]}")
    return done.stdout


def codegraph(exe, at, home):
    run([exe, "init", "-y", "."], at, home)
    db = sqlite3.connect(at / ".codegraph/codegraph.db")
    nodes = {i: (f, a, b, n) for i, f, a, b, n in db.execute("select id,file_path,start_line,end_line,name from nodes where kind != 'file'")}
    return [nodes[a] + nodes[b] for a, b in db.execute("select distinct source,target from edges where kind='calls'") if a in nodes and b in nodes]


def repowise(exe, at, home):
    # It reads the history of every file for other answers; calls do not come from there.
    shutil.rmtree(at / ".git", ignore_errors=True)
    run([exe, "init", "--no-prose", "-y", "--no-hook", "--no-editor-setup", "--no-claude-md", "--embedder", "mock", "."], at, home)
    db = sqlite3.connect(at / ".repowise/wiki.db")
    rows = db.execute("select node_id,file_path,start_line,end_line,name from graph_nodes where start_line is not null and file_path is not null")
    nodes = {i: (f, a, b or a, re.split(r"\.|::", n or "")[-1]) for i, f, a, b, n in rows}
    return [nodes[a] + nodes[b] for a, b in db.execute("select distinct source_node_id,target_node_id from graph_edges where edge_type='calls'") if a in nodes and b in nodes]


def systems(exe, at, home):
    defs, edges = {}, set()
    for row in run([exe, at, "--sites"], at, home).split("\n"):
        part = row.split("\t")
        if row.startswith("#"):
            defs[(part[0][1:], int(part[1]))] = (part[0][1:], int(part[1]), int(part[2]), part[3].split(".")[-1])
        elif len(part) > 5 and part[3] == "Known" and part[5]:
            file, line = part[5].rsplit(":", 1)
            for to in filter(None, part[4].split(",")):
                path, first, last = to.rsplit(":", 2)
                target = defs.get((path, int(first)))
                source = defs.get((file, int(line)))
                if source:
                    edges.add(source + (path, int(first), int(last), target[3] if target else part[2]))
    return sorted(edges), sorted(set(defs.values()))


def read(repository, out, tools):
    out.mkdir(parents=True, exist_ok=True)
    for name, exe in tools.items():
        if (out / f"{name}.json").exists():
            continue
        with tempfile.TemporaryDirectory(prefix="rivals-") as place:
            at, home = Path(place) / repository.name, Path(place) / "home"
            home.mkdir()
            shutil.copytree(repository, at, symlinks=True)
            began = time.monotonic()
            found = globals()[name](exe.resolve(), at, home)
            found, defs = found if name == "systems" else (found, None)
            (out / f"{name}.json").write_text(json.dumps({"s": round(time.monotonic() - began, 1), "edges": found, "defs": defs}))


def score(repository, referee, out):
    truth, defs = json.loads(referee.read_text()), collections.defaultdict(list)
    for file, first, last, _ in json.loads((out / "systems.json").read_text())["defs"]:
        defs[file].append((first, last))
    files, texts = set(truth["files"]), {}

    def spelled(file, line, name):
        if file not in texts:
            texts[file] = (repository / file).read_text(errors="replace").split("\n")
        return re.search(r"\b" + re.escape(name) + r"\s*[(<{]", " ".join(texts[file][line - 1:line + 1]))

    sites = collections.defaultdict(list)  # line, name, target; None: a library's, "?": not known to the referee
    for file, line, name, to, *_ in truth["sites"]:
        if "units" in truth and (not re.match(r"\w+$", name) or not spelled(file, line, name)):
            continue
        if not any(a <= line <= b for a, b in defs[file]):
            continue
        if isinstance(to, list) and to and isinstance(to[0], list):  # seen with several types at run time
            to = to[0] if len(to) == 1 else "?"
        if isinstance(to, list) and len(to) > 1 and isinstance(to[1], int):
            to = None if to[0].startswith("../") else (to[0], to[1])
        else:
            to = None if to == "library" else "?"
        sites[file].append((line, name, to))
    for all_ in sites.values():
        all_.sort(key=lambda s: s[0])
    total = {}
    for path in sorted(out.glob("*.json")):
        if path.name == "score.json":
            continue
        data, hits, right, beside, wrong = json.loads(path.read_text()), set(), 0, 0, 0
        for file, a, b, _, to, first, last, name in data["edges"]:
            here = sites.get(file)
            if not here:
                continue
            here = here[bisect.bisect_left(here, a, key=lambda s: s[0]):bisect.bisect_right(here, b, key=lambda s: s[0])]
            own = [s for s in here if isinstance(s[2], tuple)]
            found = [s for s in own if s[2][0] == to and first - 3 <= s[2][1] <= last]
            hits.update((file, *s) for s in found)
            if found:
                right += 1
            elif any(s[1] == name and s[2] == "?" for s in here):
                continue
            elif any(s[1] == name and s[2][0].rpartition("/")[0] == to.rpartition("/")[0] for s in own):
                beside += 1  # another of that name in the same folder
            elif any(s[1] == name for s in here):
                wrong += 1
        own = {(f, *s) for f, all_ in sites.items() for s in all_ if isinstance(s[2], tuple)}
        recall, precision, strict = len(hits) / max(len(own), 1), (right + beside) / max(right + beside + wrong, 1), right / max(right + beside + wrong, 1)
        total[path.stem] = {"sites": len(own), "found": len(hits), "right": right, "other overload": beside, "wrong": wrong, "recall": round(100 * recall, 1), "precision": round(100 * precision, 1),
                            "f1": round(200 * recall * precision / max(recall + precision, 1e-9), 1), "strict_precision": round(100 * strict, 1), "index_s": data["s"]}
    print(json.dumps(total))


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("what", choices=("read", "score"))
    args.add_argument("rest", nargs="+", type=Path)
    for tool in ("codegraph", "repowise", "systems"):
        args.add_argument("--" + tool, type=Path)
    given = args.parse_args()
    if given.what == "read":
        read(given.rest[0].resolve(), given.rest[1].resolve(), {t: getattr(given, t) for t in ("systems", "codegraph", "repowise") if getattr(given, t)})
    else:
        score(given.rest[0], given.rest[1], given.rest[2])
