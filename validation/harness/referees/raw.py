#!/usr/bin/env python3
"""Keeps what referees and tools said about a set of projects in one small file, and counts it again from there.

usage: raw.py pack <out.json.xz> <revisions.txt> <referee folder> <answers folder>
       raw.py unpack <in.json.xz> <folder>             referee/<project>.json, answers/<project>/<tool>.json, revisions.txt
       raw.py count <in.json.xz> <folder> [project]    unpacks, fetches every project at its revision, scores it with rivals.py and prints F1

The columns are kept one by one, paths by number: the file is a tenth of the answers packed as they come."""
import json
import lzma
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def columns(rows, paths):
    """Rows of any shape as columns; a path becomes its number."""
    def small(value):
        if isinstance(value, str) and ("/" in value or "." in value) and len(value) > 3:
            return {"p": paths.setdefault(value, len(paths))}
        return [small(v) for v in value] if isinstance(value, list) else value
    wide = max(map(len, rows), default=0)
    rows = [[small(v) for v in row] + [None] * (wide - len(row)) + [len(row)] for row in rows]
    return [list(c) for c in zip(*rows)]


def rows(columns, paths):
    def whole(value):
        if isinstance(value, dict):
            return paths[value["p"]]
        return [whole(v) for v in value] if isinstance(value, list) else value
    return [[whole(v) for v in row[:row[-1]]] for row in zip(*columns)]


def pack(out, revisions, referee, answers):
    names, all_of = {}, {}
    for line in Path(revisions).read_text().split("\n"):
        if line.strip():
            name, revision = line.split()
            names[name.replace("/", "_")] = revision
    for name, revision in sorted(names.items()):
        paths, told = {}, json.loads((Path(referee) / f"{name}.json").read_text())
        one = {"revision": revision, "referee": {k: v for k, v in told.items() if k not in ("files", "sites", "defs")}}
        one["files"] = [paths.setdefault(f, len(paths)) for f in told["files"]]
        one["sites"] = columns(sorted(told["sites"], key=str), paths)
        if "defs" in told:
            one["defs"] = columns(sorted(told["defs"], key=str), paths)
        one["tools"] = {f.stem: columns(sorted(json.loads(f.read_text())["edges"], key=str), paths)
                        for f in sorted((Path(answers) / name).glob("*.json")) if f.stem in ("codaris", "codegraph", "repowise")}
        all_of[name] = {**one, "paths": list(paths)}
    text = json.dumps(all_of, separators=(",", ":"), ensure_ascii=False)
    Path(out).write_bytes(lzma.compress(text.encode(), preset=9 | lzma.PRESET_EXTREME))
    print(len(all_of), "projects,", Path(out).stat().st_size, "bytes")


def unpack(packed, folder):
    folder, all_of = Path(folder), json.loads(lzma.decompress(Path(packed).read_bytes()))
    (folder / "referee").mkdir(parents=True, exist_ok=True)
    for name, one in all_of.items():
        paths = one["paths"]
        told = {**one["referee"], "files": [paths[n] for n in one["files"]], "sites": rows(one["sites"], paths)}
        if "defs" in one:
            told["defs"] = rows(one["defs"], paths)
        (folder / "referee" / f"{name}.json").write_text(json.dumps(told))
        (folder / "answers" / name).mkdir(parents=True, exist_ok=True)
        for tool, edges in one["tools"].items():
            (folder / "answers" / name / f"{tool}.json").write_text(json.dumps({"s": 0, "edges": rows(edges, paths)}))
    (folder / "revisions.txt").write_text("".join(f"{n} {o['revision']}\n" for n, o in all_of.items()))
    return all_of


def count(packed, folder, only=""):
    all_of, folder = unpack(packed, folder), Path(folder).resolve()
    for name, one in all_of.items():
        if only not in name:
            continue
        at = folder / "projects" / name
        if not at.exists():
            at.mkdir(parents=True)
            owner, _, project = name.partition("_")
            for step in (["init", "-q"], ["fetch", "-q", "--depth", "1", f"https://github.com/{owner}/{project}", one["revision"]], ["checkout", "-q", "FETCH_HEAD"]):
                subprocess.run(["git", "-C", str(at), *step], check=True)
        said = subprocess.run([sys.executable, str(HERE / "rivals.py"), "score", str(at), str(folder / "referee" / f"{name}.json"), str(folder / "answers" / name)],
                              check=True, capture_output=True, text=True).stdout
        print(name, *(f"{tool} {v['f1']}" for tool, v in json.loads(said).items()), flush=True)


if __name__ == "__main__":
    if len(sys.argv) < 4 or sys.argv[1] not in ("pack", "unpack", "count"):
        sys.exit(__doc__)
    globals()[sys.argv[1]](*sys.argv[2:])
