#!/usr/bin/env python3
"""The answers of ../relations_oracle.mjs (the TypeScript compiler) and ../relations_oracle.py (pyright) in the shape that rivals.py reads.

usage: from_relations.py <answers.json> <out.json>

A called variable or parameter is no function of the project: a tool that links the call to one of that name is wrong. A constant that stands for
a function (`const f = g`) may be answered with that function. A declaration file (`x.d.ts`, `x.pyi`) describes code that is elsewhere, so a call
that the referee follows only that far is not judged."""
import json
import sys
from pathlib import Path

FUNCTIONS = {"function", "method", "class"}


def place(site):
    if site["status"] != "internal":
        return "library" if site["status"] == "external" else None
    found = [t for t in site["targets"] + site.get("via", []) if t[3] in FUNCTIONS]
    if not found:
        return "library" if all(t[3] in ("param", "variable") for t in site["targets"]) else None
    if any(t[0].endswith((".d.ts", ".d.mts", ".d.cts", ".pyi")) for t in found):
        return None
    return [[t[0], t[1]] for t in found]


if __name__ == "__main__":
    answers, sites = json.loads(Path(sys.argv[1]).read_text())["files"], []
    for file, said in sorted(answers.items()):
        for site in said["sites"]:
            if site["kind"] != "reference":
                around = site.get("callers") or []
                sites.append([file, site["line"], site["name"], place(site), [file, around[0][0]] if around else None])
    Path(sys.argv[2]).write_text(json.dumps({"files": sorted(answers), "callers": "exact", "sites": sites}))
