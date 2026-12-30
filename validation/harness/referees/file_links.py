"""How many of the files that a file calls into does the map hold?

usage: file_links.py GRAPH.json CALLS.json, with the output of the example `arch_graph` and the calls of a referee.
"""

import json
import sys


def pairs_called(sites):
    """(file, called file) of each call that a referee binds to one definition of the project."""
    found = set()
    for path, _line, _name, to, *_ in sites:
        targets = to if to and isinstance(to[0], list) else [to]
        if len(targets) != 1 or not isinstance(targets[0], list):
            continue
        other = str(targets[0][0])
        if other != path and not other.startswith((".", "<")):
            found.add((path, other))
    return found


def score(graph, sites):
    links = {(edge[0], edge[1]) for edge in graph["edges"]}
    called = pairs_called(sites)
    both = len(links & called)
    return {
        "links": len(links),
        "called": len(called),
        "found": both / len(called) if called else None,
        "links_with_a_call": both / len(links) if links else None,
    }


if __name__ == "__main__":
    with open(sys.argv[1]) as graph, open(sys.argv[2]) as calls:
        print(json.dumps(score(json.load(graph), json.load(calls)["sites"])))
